package main

import (
	"bytes"
	"context"
	"crypto/ecdh"
	"crypto/rand"
	"encoding/base64"
	"fmt"
	"net"
	"net/netip"
	"testing"
	"time"

	"golang.zx2c4.com/wireguard/device"
	"golang.zx2c4.com/wireguard/tun/tuntest"
)

func TestTwoWireGuardPeersRequireHandshakeAndCarryOnlyAllowedPackets(t *testing.T) {
	left, right := udpPair(t)
	key := func() *ecdh.PrivateKey { k, _ := ecdh.X25519().GenerateKey(rand.Reader); return k }
	one, two := key(), key()
	server := tuntest.NewChannelTUN()
	client := tuntest.NewChannelTUN()
	local := netip.MustParseAddr("192.168.111.2")
	target := netip.MustParseAddr("10.11.12.1")
	route := netip.MustParsePrefix("10.11.12.0/24")
	// Model the gateway as a listener. Configuring both peers as active
	// clients starts two competing handshakes before the fixture is ready.
	a := device.NewDevice(server.TUN(), &udpBind{socket: right, peer: left.LocalAddr().(*net.UDPAddr).AddrPort()}, device.NewLogger(device.LogLevelSilent, ""))
	defer a.Close()
	cfg := fmt.Sprintf("private_key=%x\npublic_key=%x\nallowed_ip=%s\n", two.Bytes(), one.PublicKey().Bytes(), netip.PrefixFrom(local, 32))
	if a.IpcSet(cfg) != nil || a.Up() != nil {
		t.Fatal("passive gateway setup")
	}
	b, err := startWG(client.TUN(), &udpBind{socket: left, peer: right.LocalAddr().(*net.UDPAddr).AddrPort()}, one, two.PublicKey().Bytes(), []netip.Prefix{route})
	if err != nil {
		t.Fatal(err)
	}
	defer b.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 6*time.Second)
	defer cancel()
	if !waitHandshake(ctx, b) {
		t.Fatal("no authenticated WireGuard handshake")
	}
	ping := tuntest.Ping(target, local)
	for _, packet := range [][]byte{tuntest.Ping(netip.MustParseAddr("198.51.100.2"), local), ping} {
		select {
		case client.Outbound <- packet:
		case <-ctx.Done():
			t.Fatal("client read timeout")
		}
	}
	select {
	case got := <-server.Inbound:
		if !bytes.Equal(got, ping) {
			t.Fatal("packet changed or unexpected route escaped")
		}
	case <-ctx.Done():
		t.Fatal("peer did not receive the packet")
	}
	stats := measure(b)
	if stats.Handshake == 0 || stats.Sent == 0 {
		t.Fatal("bad telemetry")
	}
}

func TestNeverReportConnectedJustBecauseAnAdapterExists(t *testing.T) {
	sock, unused := udpPair(t)
	t1 := tuntest.NewChannelTUN()
	private, _ := ecdh.X25519().GenerateKey(rand.Reader)
	unavailable, _ := ecdh.X25519().GenerateKey(rand.Reader)
	dev, err := startWG(t1.TUN(), &udpBind{socket: sock, peer: unused.LocalAddr().(*net.UDPAddr).AddrPort()}, private, unavailable.PublicKey().Bytes(), []netip.Prefix{netip.MustParsePrefix("10.0.0.0/24")})
	if err != nil {
		t.Fatal(err)
	}
	defer dev.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 200*time.Millisecond)
	defer cancel()
	if waitHandshake(ctx, dev) {
		t.Fatal("connected to a silent endpoint")
	}
}

func TestNoRoutesFromServerData(t *testing.T) {
	peer, _ := ecdh.X25519().GenerateKey(rand.Reader)
	good := negotiation{IP: "192.168.12.5/24", Server: serverInfo{Key: base64.StdEncoding.EncodeToString(peer.PublicKey().Bytes()), Echo: "fd37::1", EchoPort: 1234, Tunnel: "fd37::2"}}
	ep := netip.MustParseAddrPort("192.0.2.5:8080")
	routes := []netip.Prefix{netip.MustParsePrefix("172.22.1.0/24")}
	conf, err := tunnelPlan(good, ep, routes, nil)
	if err != nil || conf.addresses[0].Bits() != 32 || len(conf.routes) != 2 || conf.routes[1].String() != "fd37::1/128" {
		t.Fatalf("bad split plan %v", err)
	}
	for _, mutate := range []func(*negotiation){
		func(n *negotiation) { n.IP = "0.0.0.0" },
		func(n *negotiation) { n.IP = "172.22.1.2" },
		func(n *negotiation) { n.Server.Key = "invalid\nallowed_ip=0.0.0.0/0" },
		func(n *negotiation) { n.Server.Echo = "2001:db8::1" },
		func(n *negotiation) { n.Server.Tunnel = "fd37::1" },
	} {
		n := good
		mutate(&n)
		if _, err := tunnelPlan(n, ep, routes, nil); err == nil {
			t.Fatal("untrusted settings accepted")
		}
	}
	if _, err := tunnelPlan(good, netip.MustParseAddrPort("172.22.1.3:1234"), routes, nil); err == nil {
		t.Fatal("route would swallow the peer endpoint")
	}
}

// The STUN endpoint accepts the client's initiation, but the WireGuard
// responder uses a different port on the same gateway address.
func TestWireGuardReturnPortAfterNomination(t *testing.T) {
	client, original := udpPair(t)
	active, gateway := udpPair(t)
	addr := func(c *net.UDPConn) netip.AddrPort { return c.LocalAddr().(*net.UDPAddr).AddrPort() }
	secret, _ := ecdh.X25519().GenerateKey(rand.Reader)
	remote, _ := ecdh.X25519().GenerateKey(rand.Reader)
	lan := netip.MustParsePrefix("192.168.0.0/24")
	host := netip.MustParsePrefix("10.9.8.7/32")
	responder := device.NewDevice(tuntest.NewChannelTUN().TUN(), &udpBind{socket: gateway, peer: addr(active)}, device.NewLogger(device.LogLevelSilent, ""))
	defer responder.Close()
	cfg := fmt.Sprintf("private_key=%x\npublic_key=%x\nallowed_ip=%s\n", remote.Bytes(), secret.PublicKey().Bytes(), host)
	if responder.IpcSet(cfg) != nil || responder.Up() != nil {
		t.Fatal("passive responder setup")
	}
	bind := &udpBind{socket: client, peer: addr(original)}
	trace := &handshakeTrace{}
	bind.trace.Store(trace)
	path, err := startWG(tuntest.NewChannelTUN().TUN(), bind, secret, remote.PublicKey().Bytes(), []netip.Prefix{lan})
	if err != nil {
		t.Fatal(err)
	}
	defer path.Close()
	read := func(c *net.UDPConn, from netip.AddrPort, want byte) []byte {
		t.Helper()
		var buf [1600]byte
		c.SetReadDeadline(time.Now().Add(1500 * time.Millisecond))
		n, src, err := c.ReadFromUDPAddrPort(buf[:])
		if err != nil || src != from || n == 0 || buf[0] != want {
			t.Fatalf("missing WireGuard packet type %d: %v", want, err)
		}
		return buf[:n]
	}
	init := read(original, addr(client), device.MessageInitiationType)
	// A response-shaped datagram does not prove a port change.
	invalid := make([]byte, device.MessageResponseSize)
	invalid[0] = device.MessageResponseType
	active.WriteToUDPAddrPort(invalid, addr(client))
	time.Sleep(60 * time.Millisecond)
	if bind.port.Load() != uint32(addr(original).Port()) || measure(path).Handshake > 0 {
		t.Fatal("unverified response redirected the client")
	}
	active.WriteToUDPAddrPort(init, addr(gateway))
	reply := read(active, addr(gateway), device.MessageResponseType)
	active.WriteToUDPAddrPort(reply, addr(client))
	ctx, cancel := context.WithTimeout(context.Background(), 1500*time.Millisecond)
	defer cancel()
	if !waitHandshake(ctx, path) {
		t.Fatal("same gateway replied from a new port but the handshake failed")
	}
	if stats := trace.report(); stats.Sent < 1 || stats.Replies != 2 || stats.OtherPort != 2 {
		t.Fatalf("unexpected response counts %+v", stats)
	}
	confirm := read(active, addr(client), device.MessageTransportType)
	active.WriteToUDPAddrPort(confirm, addr(gateway))
	if !waitHandshake(ctx, responder) {
		t.Fatal("gateway never confirmed the tunnel")
	}
}
