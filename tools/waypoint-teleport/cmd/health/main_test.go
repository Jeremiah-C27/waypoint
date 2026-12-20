package main

import (
	"bytes"
	"crypto/ed25519"
	"crypto/rand"
	"fmt"
	"io"
	"net"
	"strings"
	"testing"
	"time"

	"golang.org/x/crypto/ssh"
)

func TestLocal(t *testing.T) {
	for _, s := range []string{"172.16.42.1", "172.16.42.255", "172.16.43.108", "127.0.0.1", ""} {
		if local(s) != nil {
			t.Fatal(s)
		}
	}
	if local("172.16.42.108") == nil {
		t.Fatal("missing USB address")
	}
}

func TestVerifiedStream(t *testing.T) {
	for _, trusted := range []bool{false, true} {
		t.Run(fmt.Sprint(trusted), func(t *testing.T) {
			_, priv, err := ed25519.GenerateKey(rand.Reader)
			if err != nil {
				t.Fatal(err)
			}
			signer, err := ssh.NewSignerFromKey(priv)
			if err != nil {
				t.Fatal(err)
			}
			server := &ssh.ServerConfig{PasswordCallback: func(_ ssh.ConnMetadata, p []byte) (*ssh.Permissions, error) {
				if !trusted || string(p) != "fixture" {
					return nil, fmt.Errorf("unexpected authentication")
				}
				return nil, nil
			}}
			server.AddHostKey(signer)
			l, err := net.Listen("tcp4", "127.0.0.1:0")
			if err != nil {
				t.Fatal(err)
			}
			defer l.Close()
			done := make(chan error, 1)
			go func() { done <- serve(l, server) }()
			c, err := net.Dial("tcp4", l.Addr().String())
			if err != nil {
				t.Fatal(err)
			}
			defer c.Close()
			in := strings.NewReader("fixture")
			var out bytes.Buffer
			check := ssh.FixedHostKey(signer.PublicKey())
			if !trusted {
				check = func(string, net.Addr, ssh.PublicKey) error { return fmt.Errorf("changed host") }
			}
			err = stream(c, check, in, &out)
			c.Close()
			serverErr := <-done
			if !trusted {
				if err == nil || in.Len() != 7 || out.String() != "untrusted\x00" {
					t.Fatal("host trust check failed")
				}
			} else if err != nil || serverErr != nil || out.String() != "host "+ssh.FingerprintSHA256(signer.PublicKey())+"\x00uptime 123\n\x00" {
				t.Fatal(err, serverErr, out.String())
			}
		})
	}
}

func serve(l net.Listener, config *ssh.ServerConfig) error {
	c, err := l.Accept()
	if err != nil {
		return err
	}
	defer c.Close()
	c.SetDeadline(time.Now().Add(5 * time.Second))
	conn, channels, requests, err := ssh.NewServerConn(c, config)
	if err != nil {
		return err
	}
	defer conn.Close()
	go ssh.DiscardRequests(requests)
	next := <-channels
	if next == nil || next.ChannelType() != "session" {
		return fmt.Errorf("missing session")
	}
	ch, reqs, err := next.Accept()
	if err != nil {
		return err
	}
	defer ch.Close()
	req := <-reqs
	if req == nil || req.Type != "exec" || !bytes.Contains(req.Payload, []byte(status)) || !bytes.Contains(req.Payload, []byte("sleep 1")) {
		return fmt.Errorf("expected report")
	}
	req.Reply(true, nil)
	io.WriteString(ch, "uptime 123\n\x00")
	_, err = ch.SendRequest("exit-status", false, ssh.Marshal(struct{ Code uint32 }{0}))
	return err
}
