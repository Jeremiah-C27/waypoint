// Each selected-site request has a separate broker connection. Only the
// fixed operations below can be sent. The UI cannot supply a method or path.
package main

import (
	"bytes"
	"compress/flate"
	"compress/zlib"
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"time"

	"github.com/aws/aws-sdk-go-v2/aws"
	v4 "github.com/aws/aws-sdk-go-v2/aws/signer/v4"
	"github.com/coder/websocket"
	"github.com/eclipse/paho.mqtt.golang/packets"
)

type identity struct {
	ID   string `json:"client_id"`
	Name string `json:"client_name"`
}
type accessGrant struct{ Secret, Token string }

func uuid() string {
	var b [16]byte
	rand.Read(b[:])
	b[6] = b[6]&0x0f | 0x40
	b[8] = b[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[:4], b[4:6], b[6:8], b[8:10], b[10:])
}

func brokerURL(ctx context.Context, keys aws.Credentials) (string, error) {
	r, _ := http.NewRequestWithContext(ctx, "GET", "https://"+mqttHost+"/mqtt?X-Amz-Expires=300", nil)
	digest := sha256.Sum256(nil)
	// AWS IoT Core requires the temporary token after the signature.
	signed, _, err := v4.NewSigner().PresignHTTP(ctx, keys, r, hex.EncodeToString(digest[:]), "iotdevicegateway", region, time.Now().UTC(),
		func(o *v4.SignerOptions) { o.DisableSessionToken = true })
	if err != nil {
		return "", errSignaling
	}
	u, err := url.Parse(signed)
	if err != nil || u.Host != mqttHost {
		return "", errSignaling
	}
	u.Scheme = "wss"
	u.RawQuery += "&X-Amz-Security-Token=" + url.QueryEscape(keys.SessionToken)
	return u.String(), nil
}

func (a *account) access(ctx context.Context, g grant, target site, who identity) (accessGrant, error) {
	ctx, cancel := context.WithTimeout(ctx, 35*time.Second)
	defer cancel()
	var result accessGrant
	err := a.withConsole(ctx, g, func(stream io.ReadWriter) error {
		var err error
		result, err = askConsole(stream, g.identity, target, who)
		return err
	})
	return result, err
}

func (a *account) withConsole(ctx context.Context, g grant, run func(io.ReadWriter) error) error {
	address, err := brokerURL(ctx, g.keys)
	if err != nil {
		return err
	}
	ws, _, err := websocket.Dial(ctx, address, &websocket.DialOptions{HTTPClient: a.api, Subprotocols: []string{"mqtt"}})
	if err != nil {
		return errSignaling
	}
	defer ws.CloseNow()
	if ws.Subprotocol() != "mqtt" {
		return errSignaling
	}
	stream := websocket.NetConn(ctx, ws, websocket.MessageBinary)
	ws.SetReadLimit(256 << 10)
	return run(stream)
}

func askConsole(stream io.ReadWriter, user string, target site, who identity) (accessGrant, error) {
	if !identifier(who.ID) {
		return accessGrant{}, errInvalid
	}
	var body accessGrant
	status, err := consoleExchange(stream, user, target, &who, &body)
	if err != nil {
		return accessGrant{}, err
	}
	if status != 0 && status != 200 || body.Secret == "" || body.Token == "" {
		return accessGrant{}, errAccess
	}
	return body, nil
}

// A nil Teleport identity means a read-only network inventory request.
func consoleExchange(stream io.ReadWriter, user string, target site, who *identity, body any) (int, error) {
	if !identifier(user) || !identifier(target.Host) || !reference(target.Reference) {
		return 0, errInvalid
	}
	sendPacket := func(p packets.ControlPacket) bool {
		var b bytes.Buffer
		if p.Write(&b) != nil {
			return false
		}
		_, err := stream.Write(b.Bytes())
		return err == nil
	}
	read := func() packets.ControlPacket {
		p, err := packets.ReadPacketWithLimit(stream, 256<<10)
		if err != nil {
			return nil
		}
		return p
	}
	open := packets.NewControlPacket(packets.Connect).(*packets.ConnectPacket)
	open.ProtocolName = "MQTT"
	open.ProtocolVersion = 4
	open.ClientIdentifier = "waypoint-" + uuid()
	open.CleanSession = true
	open.Keepalive = 45
	if !sendPacket(open) {
		return 0, errSignaling
	}
	if p, ok := read().(*packets.ConnackPacket); !ok || p.ReturnCode != packets.Accepted {
		return 0, errSignaling
	}
	id := uuid()
	prefix := "client/" + user + "/"
	suffix := target.Host + "/ucp4/" + id
	topic := prefix + suffix
	sub := packets.NewControlPacket(packets.Subscribe).(*packets.SubscribePacket)
	sub.Topics = []string{topic}
	sub.Qoss = []byte{1}
	sub.MessageID = 1
	if !sendPacket(sub) {
		return 0, errSignaling
	}
	if ack, ok := read().(*packets.SubackPacket); !ok || ack.MessageID != 1 || len(ack.ReturnCodes) != 1 || ack.ReturnCodes[0] > 1 {
		return 0, errAccess
	}

	publish := packets.NewControlPacket(packets.Publish).(*packets.PublishPacket)
	publish.MessageID = 2
	publish.Qos = 1
	publish.TopicName = prefix + "device/" + suffix
	method, path := "GET", "/proxy/network/api/s/"+target.Reference+"/rest/networkconf"
	headers := map[string]string{"accept": "application/json"}
	var data any
	if list, devices := body.(*deviceList); devices {
		path = "/proxy/network/api/s/" + target.Reference + "/stat/device"
		if list.basic {
			path += "-basic"
		}
	} else if who != nil {
		method, path = "POST", "/proxy/network/v2/api/site/"+target.Reference+"/teleport/access-request"
		headers = map[string]string{"content-type": "application/json"}
		data = who
	}
	payload, err := encodeFrames(map[string]any{
		"method": method, "path": path, "id": id, "type": "httpRequest", "headers": headers,
	}, data)
	if err != nil {
		return 0, err
	}
	publish.Payload = payload
	if !sendPacket(publish) {
		return 0, errSignaling
	}
	packet := read()
	if ack, ok := packet.(*packets.PubackPacket); ok && ack.MessageID == 2 {
		packet = read()
	}
	result, ok := packet.(*packets.PublishPacket)
	if !ok || result.TopicName != topic || result.Retain || result.Qos > 1 {
		return 0, errSignaling
	}
	if result.Qos == 1 {
		ack := packets.NewControlPacket(packets.Puback).(*packets.PubackPacket)
		ack.MessageID = result.MessageID
		if !sendPacket(ack) {
			return 0, errSignaling
		}
	}
	var header struct {
		ID         string
		StatusCode int
	}
	defer clear(result.Payload)
	err = decodeFrames(result.Payload, &header, body)
	if header.ID != "" && header.ID != id {
		return 0, errProtocol
	}
	// Even an empty or non-JSON error body can carry an HTTP status.
	if header.StatusCode >= 400 && header.StatusCode <= 599 {
		return header.StatusCode, nil
	}
	if err != nil {
		return 0, errProtocol
	}
	return header.StatusCode, nil
}

// UCP4 wraps a JSON envelope and JSON body in distinct compressed frames.
func encodeFrames(envelope, body any) ([]byte, error) {
	var buf bytes.Buffer
	for i, v := range []any{envelope, body} {
		// GET carries an empty body frame, not a JSON null or object.
		var data []byte
		if v != nil {
			var err error
			data, err = json.Marshal(v)
			if err != nil {
				return nil, errProtocol
			}
		}
		offset := buf.Len()
		buf.Write([]byte{byte(i + 1), byte(1 + 2*i), 1, 0, 0, 0, 0, 0})
		z := zlib.NewWriter(&buf)
		if _, err := z.Write(data); err != nil || z.Close() != nil {
			return nil, errProtocol
		}
		binary.BigEndian.PutUint32(buf.Bytes()[offset+4:], uint32(buf.Len()-offset-8))
	}
	return buf.Bytes(), nil
}

func decodeFrames(payload []byte, envelope, body any) error {
	for i, out := range []any{envelope, body} {
		if len(payload) < 8 || payload[0] != byte(i+1) {
			return errProtocol
		}
		n := int(binary.BigEndian.Uint32(payload[4:8]))
		payload = payload[8:]
		if n <= 0 || n > len(payload) || n > 256<<10 {
			return errProtocol
		}
		reader := bytes.NewReader(payload[:n])
		z, err := zlib.NewReader(reader)
		if err != nil {
			reader.Reset(payload[:n])
			z = flate.NewReader(reader)
		}
		limit := 512 << 10
		if list, ok := out.(*deviceList); ok && !list.basic {
			// A full inventory includes large, repetitive port/radio arrays.
			// Keep the compressed cap and decode only the allowlisted fields.
			limit = 8 << 20
		}
		data, err := io.ReadAll(io.LimitReader(z, int64(limit)+1))
		z.Close()
		if err != nil || len(data) > limit || json.Unmarshal(data, out) != nil {
			clear(data)
			return errProtocol
		}
		clear(data)
		payload = payload[n:]
	}
	if len(payload) != 0 {
		return errProtocol
	}
	return nil
}
