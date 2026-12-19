package main

import (
	"bytes"
	"context"
	"crypto/ecdh"
	"crypto/rand"
	"encoding/base64"
	"net"
	"net/netip"
	"os"
	"testing"
	"time"

	"github.com/pion/stun/v3"
	"golang.zx2c4.com/wireguard/device"
	"golang.zx2c4.com/wireguard/tun/tuntest"
)

// Let startWorker re-exec the test binary exactly as it re-execs the packaged
// helper. The ordinary test runner never requests elevation.
func TestMain(m *testing.M) {
	if len(os.Args) == 2 && os.Args[1] == "adapter" && os.Getenv("WAYPOINT_TELEPORT_LAB") == "isolated" {
		os.Exit(elevated(nil))
	}
	os.Exit(m.Run())
}

func isolatedGateway(t *testing.T) (*net.UDPConn, *ecdh.PrivateKey, negotiation) {
	requireIsolated(t)
	if _, err := ipCommand("address", "add", "198.51.100.8/32", "dev", "lo"); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ipCommand("address", "del", "198.51.100.8/32", "dev", "lo") })
	gateway, err := ecdh.X25519().GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	server, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(198, 51, 100, 8)})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { server.Close() })
	n := negotiation{IP: "192.168.223.71", Server: serverInfo{
		Key:   base64.StdEncoding.EncodeToString(gateway.PublicKey().Bytes()),
		Peers: peers{Candidates: []candidate{{"reflex", server.LocalAddr().String()}}},
	}}
	return server, gateway, n
}

func acceptClient(t *testing.T, server *net.UDPConn, gateway *ecdh.PrivateKey, n negotiation, local offer) {
	t.Helper()
	clientKey, err := base64.StdEncoding.DecodeString(local.Key)
	if err != nil || len(clientKey) != 32 {
		t.Fatal("invalid public key")
	}
	var packet [1500]byte
	server.SetReadDeadline(time.Now().Add(4 * time.Second))
	size, source, err := server.ReadFromUDPAddrPort(packet[:])
	incoming := &stun.Message{Raw: packet[:size]}
	auth := stun.NewShortTermIntegrity(local.Secret)
	if err != nil || incoming.Decode() != nil || incoming.Type != stun.BindingRequest || auth.Check(incoming) != nil {
		t.Fatalf("expected authenticated binding request: %v", err)
	}
	if source.String() != local.Peers.Candidates[0].Addr {
		t.Fatal("UDP port changed before binding")
	}
	server.SetReadDeadline(time.Time{})
	reply := stun.MustBuild(stun.NewTransactionIDSetter(incoming.TransactionID), stun.BindingSuccess, auth)
	if _, err = server.WriteToUDPAddrPort(reply.Raw, source); err != nil {
		t.Fatal(err)
	}
	// The advertised socket answers first. Only the second, previously
	// unlisted port carries the gateway's own check and WireGuard traffic.
	active, err := net.ListenUDP("udp4", &net.UDPAddr{IP: server.LocalAddr().(*net.UDPAddr).IP})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { active.Close() })
	time.Sleep(45 * time.Millisecond)
	check := stun.MustBuild(stun.TransactionID, stun.BindingRequest, auth)
	if _, err = active.WriteToUDPAddrPort(check.Raw, source); err != nil {
		t.Fatal(err)
	}
	active.SetReadDeadline(time.Now().Add(3 * time.Second))
	size, from, err := active.ReadFromUDPAddrPort(packet[:])
	ack := &stun.Message{Raw: packet[:size]}
	if err != nil || from != source || ack.Decode() != nil || ack.Type != stun.BindingSuccess ||
		ack.TransactionID != check.TransactionID || auth.Check(ack) != nil {
		t.Fatal("gateway's active port did not receive a matching authenticated acknowledgement")
	}
	active.SetReadDeadline(time.Time{})
	peer, err := startWG(tuntest.NewChannelTUN().TUN(), &udpBind{socket: active, peer: source}, gateway, clientKey, []netip.Prefix{netip.MustParsePrefix(n.IP + "/32")})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(peer.Close)
}

func TestIsolatedSTUNFailover(t *testing.T) {
	live, _, _ := isolatedGateway(t)
	open := func() *net.UDPConn {
		c, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(198, 51, 100, 8)})
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { c.Close() })
		return c
	}
	client, silent := open(), open()
	servers := []iceServer{{URLs: []string{"stun:" + silent.LocalAddr().String(), "stun:" + live.LocalAddr().String()}}}
	go func() {
		var buf [1500]byte
		live.SetReadDeadline(time.Now().Add(4 * time.Second))
		n, from, err := live.ReadFromUDPAddrPort(buf[:])
		req := &stun.Message{Raw: buf[:n]}
		if err != nil || req.Decode() != nil {
			return
		}
		mapped := stun.XORMappedAddress{IP: from.Addr().AsSlice(), Port: int(from.Port())}
		answer := stun.MustBuild(stun.NewTransactionIDSetter(req.TransactionID), stun.BindingSuccess, mapped)
		live.WriteToUDPAddrPort(answer.Raw, from)
	}()
	got, ok := externalAddress(context.Background(), client, servers)
	if !ok || got.String() != client.LocalAddr().String() {
		t.Fatal("failed to use alternate STUN server on original socket")
	}
	silent.SetReadDeadline(time.Now().Add(50 * time.Millisecond))
	if _, _, err := silent.ReadFromUDPAddrPort(make([]byte, 1500)); err != nil {
		t.Fatal("did not try first server")
	}
}

func TestIsolatedWorkerLifecycle(t *testing.T) {
	t.Run("EOF", func(t *testing.T) { runWorkerLifecycle(t, false) })
	t.Run("route-takeover", func(t *testing.T) { runWorkerLifecycle(t, true) })
}
func runWorkerLifecycle(t *testing.T, takeover bool) {
	server, gateway, n := isolatedGateway(t)
	before, err := ipCommand("route", "show")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
	defer cancel()
	w, err := startWorker(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer w.close()
	local, err := w.exchange(ctx, adapterCommand{Op: "prepare", Routes: []string{"10.77.44.0/24"}}, "offer", 6*time.Second)
	if err != nil || local.Peer == nil || len(local.Peer.Peers.Candidates) != 1 {
		t.Fatalf("offer failed: %v", err)
	}
	result := make(chan error, 1)
	var connected adapterReply
	go func() {
		var e error
		connected, e = w.exchange(ctx, adapterCommand{Op: "connect", Remote: &n}, "connected", 15*time.Second)
		result <- e
	}()
	acceptClient(t, server, gateway, n, *local.Peer)
	if err = <-result; err != nil || connected.Link == nil || connected.Link.Handshake == 0 || connected.Link.Client != n.IP {
		t.Fatalf("worker never confirmed handshake: %v", err)
	}
	status, err := w.exchange(ctx, adapterCommand{Op: "status"}, "connected", 3*time.Second)
	if err != nil || status.Link == nil || status.Link.Adapter != connected.Link.Adapter {
		t.Fatal("missing live status", err)
	}
	if routes, err := ipCommand("route", "show"); err != nil || !bytes.Contains(routes, []byte("10.77.44.0/24 dev "+status.Link.Adapter)) {
		t.Fatal("route not active")
	}
	if takeover {
		if _, err := ipCommand("route", "add", "10.77.44.9/32", "dev", "lo"); err != nil {
			t.Fatal(err)
		}
		select {
		case <-w.done:
		case <-time.After(9 * time.Second):
			t.Fatal("worker stayed up after route takeover")
		}
		if _, err := w.exchange(ctx, adapterCommand{Op: "status"}, "connected", time.Second); err != errConflict {
			t.Fatalf("missing conflict reason: %v", err)
		}
		if _, err := ipCommand("route", "del", "10.77.44.9/32", "dev", "lo"); err != nil {
			t.Fatal(err)
		}
	}
	// Simulate unexpected supervisor exit. The worker must clean up the
	// device and its routes even when no disconnect command arrives.
	if !w.close() {
		t.Fatal("worker did not exit on EOF")
	}
	if _, err = net.InterfaceByName(status.Link.Adapter); err == nil {
		t.Fatal("worker left adapter behind")
	}
	if after, err := ipCommand("route", "show"); err != nil || !bytes.Equal(before, after) {
		t.Fatal("worker left routes behind")
	}
}

// Exercise the exact case where both path checks pass on one endpoint,
// then the gateway stays silent throughout the WireGuard handshake.
func TestIsolatedHandshakeDiagnostics(t *testing.T) {
	server, _, remote := isolatedGateway(t)
	before, err := ipCommand("route", "show", "table", "all")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 45*time.Second)
	defer cancel()
	w, err := startWorker(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer w.close()
	local, err := w.exchange(ctx, adapterCommand{Op: "prepare", Routes: []string{"192.168.0.0/24"}}, "offer", 5*time.Second)
	if err != nil || local.Peer == nil {
		t.Fatal("missing offer", err)
	}
	done := make(chan error, 1)
	go func() {
		_, err := w.exchange(ctx, adapterCommand{Op: "connect", Remote: &remote}, "connected", 38*time.Second)
		done <- err
	}()
	var buf [1600]byte
	server.SetReadDeadline(time.Now().Add(4 * time.Second))
	n, peer, err := server.ReadFromUDPAddrPort(buf[:])
	key := stun.NewShortTermIntegrity(local.Peer.Secret)
	incoming := &stun.Message{Raw: buf[:n]}
	if err != nil || incoming.Decode() != nil || key.Check(incoming) != nil {
		t.Fatal("no initial check")
	}
	pong := stun.MustBuild(stun.NewTransactionIDSetter(incoming.TransactionID), stun.BindingSuccess, key)
	check := stun.MustBuild(stun.TransactionID, stun.BindingRequest, key)
	server.WriteToUDPAddrPort(check.Raw, peer)
	server.WriteToUDPAddrPort(pong.Raw, peer)
	sent := false
	for {
		n, from, err := server.ReadFromUDPAddrPort(buf[:])
		if err != nil || from != peer {
			t.Fatal("expected gateway traffic", err)
		}
		if n == device.MessageInitiationSize && buf[0] == device.MessageInitiationType {
			sent = true
			check = stun.MustBuild(stun.TransactionID, stun.BindingRequest, key)
			server.WriteToUDPAddrPort(check.Raw, peer)
			continue
		}
		response := &stun.Message{Raw: buf[:n]}
		if sent && response.Decode() == nil && response.Type == stun.BindingSuccess && response.TransactionID == check.TransactionID && key.Check(response) == nil {
			break
		}
	}
	result := <-done
	fail, ok := result.(*handshakeFailure)
	if !ok || fail.error != errHandshake || fail.report.Sent < 1 || fail.report.Checks != 1 || fail.report.Replies != 0 || fail.report.ReadErrors != 0 || fail.report.WriteErrors != 0 {
		t.Fatalf("unexpected handshake diagnostic: %v", result)
	}
	t.Logf("silent gateway counts %+v", fail.report)
	if after, err := ipCommand("route", "show", "table", "all"); err != nil || !bytes.Equal(before, after) {
		t.Fatal("failed handshake changed routes")
	}
	requireIsolated(t)
}
