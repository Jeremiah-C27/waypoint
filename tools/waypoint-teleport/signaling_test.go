package main

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/url"
	"strings"
	"testing"
	"time"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/eclipse/paho.mqtt.golang/packets"
)

func TestSignedWebsocketUsesDedicatedMQTTIdentity(t *testing.T) {
	addr, err := brokerURL(context.Background(), aws.Credentials{AccessKeyID: "fake", SecretAccessKey: "fake", SessionToken: "a/+= b"})
	parsed, _ := url.Parse(addr)
	if err != nil || parsed.Host != mqttHost || parsed.Path != "/mqtt" || parsed.Scheme != "wss" || parsed.Query().Get("X-Amz-Security-Token") != "a/+= b" || parsed.Query().Get("X-Amz-SignedHeaders") != "host" || len(parsed.Query().Get("X-Amz-Signature")) != 64 {
		t.Fatal("invalid MQTT URL")
	}
}

func TestConsoleGrantRequiresExactUserAndSite(t *testing.T) {
	for _, wrong := range []bool{true, false} {
		client, server := net.Pipe()
		deadline := time.Now().Add(3 * time.Second)
		client.SetDeadline(deadline)
		server.SetDeadline(deadline)
		done := make(chan error, 1)
		go func() { defer server.Close(); done <- fakeMQTT(server, wrong, "device-id", "west") }()
		access, err := askConsole(client, "user:1", newSite("site:2", "west", "Office"), identity{"device-id", "Waypoint"})
		client.Close()
		if e := <-done; e != nil {
			t.Fatal(e)
		}
		if wrong && err == nil || !wrong && (err != nil || access.Secret != "example" || access.Token != "test") {
			t.Fatalf("wrong=%v, error=%v", wrong, err)
		}
	}
	for _, id := range []string{"", "site/name", "site#", "site+", ".."} {
		if _, err := askConsole(&bytes.Buffer{}, "user", newSite(id, "default", "Office"), identity{"device-id", "Waypoint"}); err != errInvalid {
			t.Fatal("unscoped MQTT target")
		}
		if _, err := askConsole(&bytes.Buffer{}, "user", newSite("site:2", id, "Office"), identity{"device-id", "Waypoint"}); err != errInvalid {
			t.Fatal("unscoped site reference")
		}
	}
}

func fakeMQTT(rw io.ReadWriter, wrong bool, expectedDevice, expectedReference string) error {
	return fakeConsole(rw, wrong, expectedDevice, expectedReference, 200)
}
func fakeConsole(rw io.ReadWriter, wrong bool, expectedDevice, expectedReference string, status int) error {
	read := func() packets.ControlPacket { r, _ := packets.ReadPacket(rw); return r }
	if p, ok := read().(*packets.ConnectPacket); !ok || !p.CleanSession || p.ProtocolVersion != 4 {
		return errSession
	}
	if packets.NewControlPacket(packets.Connack).Write(rw) != nil {
		return errAccess
	}
	sub, ok := read().(*packets.SubscribePacket)
	if !ok || len(sub.Topics) != 1 || !strings.HasPrefix(sub.Topics[0], "client/user:1/site:2/ucp4/") {
		return errDirectory
	}
	ack := packets.NewControlPacket(packets.Suback).(*packets.SubackPacket)
	ack.MessageID = sub.MessageID
	ack.ReturnCodes = []byte{1}
	if ack.Write(rw) != nil {
		return errSignaling
	}
	publish, ok := read().(*packets.PublishPacket)
	if !ok || publish.TopicName != strings.Replace(sub.Topics[0], "/site:2/", "/device/site:2/", 1) || publish.Qos != 1 {
		return errProtocol
	}
	var envelope struct{ Path, Method, ID string }
	var payload struct {
		Client string `json:"client_id"`
	}
	if expectedDevice == "" {
		expected, err := encodeFrames(map[string]any{
			"id":   strings.TrimPrefix(sub.Topics[0], "client/user:1/site:2/ucp4/"),
			"type": "httpRequest", "method": "GET", "path": "/proxy/network/api/s/" + expectedReference + "/rest/networkconf", "headers": map[string]string{"accept": "application/json"},
		}, nil)
		if err != nil || !bytes.Equal(publish.Payload, expected) {
			return errInvalid
		}
		envelope.ID = strings.TrimPrefix(sub.Topics[0], "client/user:1/site:2/ucp4/")
	} else if decodeFrames(publish.Payload, &envelope, &payload) != nil || envelope.Path != "/proxy/network/v2/api/site/"+expectedReference+"/teleport/access-request" || envelope.Method != "POST" || !strings.HasSuffix(sub.Topics[0], "/"+envelope.ID) || payload.Client != expectedDevice {
		return errInvalid
	}
	receipt := packets.NewControlPacket(packets.Puback).(*packets.PubackPacket)
	receipt.MessageID = publish.MessageID
	if receipt.Write(rw) != nil {
		return errBusy
	}
	reply := packets.NewControlPacket(packets.Publish).(*packets.PublishPacket)
	reply.TopicName = sub.Topics[0]
	if wrong {
		reply.TopicName = strings.Replace(reply.TopicName, "site:2", "site:3", 1)
	}
	reply.Payload, _ = encodeFrames(map[string]any{"id": envelope.ID, "statusCode": 200}, map[string]string{"secret": "example", "token": "test"})
	if expectedDevice == "" {
		reply.Payload, _ = encodeFrames(map[string]any{"id": envelope.ID, "statusCode": status}, map[string]any{
			"meta": map[string]string{"rc": "ok"}, "data": []map[string]string{{"name": "test", "purpose": "corporate", "ip_subnet": "10.19.20.1/24"}},
		})
	}
	return reply.Write(rw)
}

func TestFrameBoundsAndCloudReplyTypes(t *testing.T) {
	encoded, _ := encodeFrames(map[string]any{}, map[string]any{"ok": true})
	for _, data := range [][]byte{nil, {0}, encoded[:len(encoded)-1], append(encoded, 0), bytes.Repeat([]byte{255}, 512)} {
		var a, b any
		if decodeFrames(data, &a, &b) == nil {
			t.Fatal("accepted invalid UCP frame")
		}
	}
	var seen int
	a := newAccount(responder(func(r *http.Request) *http.Response {
		seen++
		if seen == 1 {
			var cmd struct {
				Token   string
				Payload map[string]any
			}
			if json.NewDecoder(r.Body).Decode(&cmd) != nil || cmd.Token != "test" || cmd.Payload["request_type"] != "GET_ICE_CONFIGURATION" || cmd.Payload["secret"] != "fake" {
				t.Fatal("unexpected RPC")
			}
			return reply(200, `{"teleportRequestId":"example-id"}`)
		}
		if r.URL.String() != cloudURL+"/teleport/example-id" || r.Method != "GET" {
			t.Fatal("wrong request id")
		}
		return reply(200, `{"response_type":"DENIED"}`)
	}))
	if _, err := a.ice(context.Background(), grant{}, accessGrant{Token: "test", Secret: "fake"}); err == nil {
		t.Fatal("bad cloud response")
	}
}
