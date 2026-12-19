package main

import (
	"context"
	"net"
	"net/netip"
	"testing"
	"time"

	"github.com/pion/stun/v3"
)

func udpPair(t *testing.T) (*net.UDPConn, *net.UDPConn) {
	t.Helper()
	open := func() *net.UDPConn {
		c, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { c.Close() })
		return c
	}
	return open(), open()
}

func TestNegotiationRequiresAuthenticatedPath(t *testing.T) {
	for _, good := range []bool{false, true} {
		client, remote := udpPair(t)
		key := stun.NewShortTermIntegrity("fixture-only")
		addr := remote.LocalAddr().(*net.UDPAddr).AddrPort()
		if len(endpoints([]candidate{{"turn", "1.2.3.4:1200"}, {"iface", addr.String()}, {"reflex", "0.0.0.0:1"}, {"reflex", "1.1.1.1:0"}})) != 0 {
			t.Fatal("invalid candidate")
		}
		ctx, cancel := context.WithTimeout(context.Background(), 650*time.Millisecond)
		result := make(chan bool, 1)
		go func() {
			var buf [1500]byte
			remote.SetDeadline(time.Now().Add(time.Second))
			n, peer, err := remote.ReadFromUDPAddrPort(buf[:])
			req := &stun.Message{Raw: buf[:n]}
			if err != nil || req.Decode() != nil || key.Check(req) != nil {
				result <- false
				return
			}
			if !good {
				key = stun.NewShortTermIntegrity("wrong-key")
			}
			pong := stun.MustBuild(stun.NewTransactionIDSetter(req.TransactionID), stun.BindingSuccess, key)
			test := stun.MustBuild(stun.TransactionID, stun.BindingRequest, key)
			remote.WriteToUDPAddrPort(test.Raw, peer)
			remote.WriteToUDPAddrPort(pong.Raw, peer)
			if good {
				n, _, err = remote.ReadFromUDPAddrPort(buf[:])
				reply := &stun.Message{Raw: buf[:n]}
				if err != nil || reply.Decode() != nil || reply.Type != stun.BindingSuccess || test.TransactionID != reply.TransactionID || key.Check(reply) != nil {
					result <- false
					return
				}
			}
			result <- true
		}()
		chosen, err := nominate(ctx, client, []netip.AddrPort{addr}, "fixture-only")
		cancel()
		if !<-result || good && (err != nil || chosen.endpoint != addr || !chosen.reciprocal || chosen.changedEndpoint) || !good && err == nil {
			t.Fatalf("unexpected path good=%t err=%v", good, err)
		}
	}
}

func TestOnlyRoutableCandidatesAndNoDuplicates(t *testing.T) {
	r := endpoints([]candidate{{"iface", "192.168.8.10:9955"}, {"reflex", "203.0.113.2:1234"}, {"iface", "192.168.8.10:9955"}, {"iface", "[::1]:10"}, {"iface", "bad:80"}})
	if len(r) != 2 || r[0].String() != "203.0.113.2:1234" {
		t.Fatal(r)
	}
}

func TestStunAdapterURLs(t *testing.T) {
	got := stunURLs([]iceServer{
		{URLs: []string{"turn:relay.invalid", "stun:a.invalid:0", "stun:user@a.invalid", "stun:bad.invalid:444?transport=tcp", "stun:a.invalid"}, Username: "user", Credential: "fixture"},
		{URLs: []string{"stun://A.invalid:3478", "stun:b.invalid:8000?transport=udp", "stun:c.invalid", "stun:d.invalid"}},
	})
	if len(got) != 1 || got[0].Username != "" || got[0].Credential != "" || len(got[0].URLs) != 3 || got[0].URLs[0] != "stun:a.invalid:3478" || got[0].URLs[1] != "stun:b.invalid:8000" || got[0].URLs[2] != "stun:c.invalid:3478" {
		t.Fatal("unexpected adapter STUN data")
	}
	if stunURLs([]iceServer{{URLs: []string{"turn:relay.invalid", "stun:?x", "stun:host.invalid:65536"}}}) != nil {
		t.Fatal("invalid STUN URL forwarded")
	}
}

// Some gateways send their own connectivity checks from a separate UDP
// port. The response to our request can arrive before or after that check.
func TestActiveGatewayPort(t *testing.T) {
	for _, replyFirst := range []bool{true, false} {
		client, advertised := udpPair(t)
		active, _ := udpPair(t)
		endpoint := func(c *net.UDPConn) netip.AddrPort { return c.LocalAddr().(*net.UDPAddr).AddrPort() }
		key := stun.NewShortTermIntegrity("synthetic")
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		defer cancel()
		done := make(chan gatewayPath, 1)
		go func() {
			chosen, _ := nominate(ctx, client, []netip.AddrPort{endpoint(advertised), endpoint(active)}, "synthetic")
			done <- chosen
		}()
		var data [1500]byte
		advertised.SetReadDeadline(time.Now().Add(time.Second))
		n, from, err := advertised.ReadFromUDPAddrPort(data[:])
		req := &stun.Message{Raw: data[:n]}
		if err != nil || req.Decode() != nil || key.Check(req) != nil {
			t.Fatal("initial check failed")
		}
		success := stun.MustBuild(stun.NewTransactionIDSetter(req.TransactionID), stun.BindingSuccess, key)
		probe := stun.MustBuild(stun.TransactionID, stun.BindingRequest, key)
		if replyFirst {
			advertised.WriteToUDPAddrPort(success.Raw, from)
			time.Sleep(40 * time.Millisecond)
		}
		active.WriteToUDPAddrPort(probe.Raw, from)
		if !replyFirst {
			time.Sleep(40 * time.Millisecond)
			advertised.WriteToUDPAddrPort(success.Raw, from)
		}
		if got := <-done; got.endpoint != endpoint(active) || !got.reciprocal || !got.changedEndpoint {
			t.Fatalf("reply first %t: did not choose the authenticated active socket", replyFirst)
		}
		active.SetReadDeadline(time.Now().Add(time.Second))
		for {
			n, _, err := active.ReadFromUDPAddrPort(data[:])
			resp := &stun.Message{Raw: data[:n]}
			if err != nil || resp.Decode() != nil || key.Check(resp) != nil {
				t.Fatal("gateway did not receive an authenticated response")
			}
			if resp.Type == stun.BindingSuccess && resp.TransactionID == probe.TransactionID {
				break
			}
		}
		cancel()
	}
}

func TestReplyOnlyIgnoresUnverifiedReturnCheck(t *testing.T) {
	client, gateway := udpPair(t)
	other, _ := udpPair(t)
	endpoint := func(c *net.UDPConn) netip.AddrPort { return c.LocalAddr().(*net.UDPAddr).AddrPort() }
	ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
	defer cancel()
	done := make(chan gatewayPath, 1)
	go func() {
		path, _ := nominate(ctx, client, []netip.AddrPort{endpoint(gateway), endpoint(other)}, "fixture")
		done <- path
	}()
	var buf [1500]byte
	gateway.SetReadDeadline(time.Now().Add(time.Second))
	n, src, err := gateway.ReadFromUDPAddrPort(buf[:])
	request := &stun.Message{Raw: buf[:n]}
	if err != nil || request.Decode() != nil {
		t.Fatal("no binding request")
	}
	key := stun.NewShortTermIntegrity("fixture")
	unverified := stun.MustBuild(stun.TransactionID, stun.BindingRequest, stun.NewShortTermIntegrity("unrelated"))
	other.WriteToUDPAddrPort(unverified.Raw, src)
	success := stun.MustBuild(stun.NewTransactionIDSetter(request.TransactionID), stun.BindingSuccess, key)
	gateway.WriteToUDPAddrPort(success.Raw, src)
	if got := <-done; got.endpoint != endpoint(gateway) || got.reciprocal || got.changedEndpoint {
		t.Fatal("invalid return check altered the selected socket")
	}
}

func TestWorkerReportsHandshakeCategory(t *testing.T) {
	for _, reason := range []error{errHandshake, errHandshakeChanged, errHandshakeReplyOnly} {
		w := worker{inbox: make(chan adapterReply, 1)}
		w.inbox <- adapterReply{State: "error", Error: reason.Error()}
		if _, err := w.receive(context.Background(), "connected", time.Second); err != reason {
			t.Fatal("lost handshake category", err)
		}
	}
}

func TestSetupAnswersGatewayAndHandsSocketToWireGuard(t *testing.T) {
	client, peer := udpPair(t)
	key := stun.NewShortTermIntegrity("setup-fixture")
	bind := &udpBind{socket: client, peer: peer.LocalAddr().(*net.UDPAddr).AddrPort()}
	trace := &handshakeTrace{integrity: key}
	bind.trace.Store(trace)
	handoff := bind.duringSetup()
	addr := client.LocalAddr().(*net.UDPAddr).AddrPort()
	probe := stun.MustBuild(stun.TransactionID, stun.BindingRequest, key)
	peer.WriteToUDPAddrPort(probe.Raw, addr)
	peer.SetReadDeadline(time.Now().Add(2 * time.Second))
	var buf [1600]byte
	n, _, err := peer.ReadFromUDPAddrPort(buf[:])
	handoff()
	msg := &stun.Message{Raw: buf[:n]}
	if err != nil || msg.Decode() != nil || key.Check(msg) != nil || msg.TransactionID != probe.TransactionID || msg.Type != stun.BindingSuccess {
		t.Fatal("setup dropped gateway check")
	}
	if report := trace.report(); report.Checks != 1 || report.ReadErrors != 0 {
		t.Fatal(report)
	}
	if _, err := peer.WriteToUDPAddrPort([]byte("handoff"), addr); err != nil {
		t.Fatal(err)
	}
	if n, _, err = client.ReadFromUDPAddrPort(buf[:]); err != nil || string(buf[:n]) != "handoff" {
		t.Fatal("deadline leaked", err)
	}
}
