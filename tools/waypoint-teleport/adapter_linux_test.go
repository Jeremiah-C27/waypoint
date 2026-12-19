package main

import (
	"bytes"
	"context"
	"crypto/ecdh"
	"crypto/rand"
	"net"
	"net/netip"
	"os"
	"strings"
	"testing"
	"time"

	"golang.zx2c4.com/wireguard/tun/tuntest"
)

// Run only in the isolated network namespace created by the test script.
func requireIsolated(t *testing.T) {
	t.Helper()
	if os.Getenv("WAYPOINT_TELEPORT_LAB") != "isolated" {
		t.Skip("needs an empty disposable network namespace and /dev/net/tun")
	}
	ifaces, err := net.Interfaces()
	if err != nil || len(ifaces) != 1 || ifaces[0].Name != "lo" || os.Geteuid() != 0 {
		t.Fatal("expected isolated loopback namespace")
	}
}
func TestIsolatedAdapter(t *testing.T) {
	requireIsolated(t)
	before, _ := ipCommand("route", "show")
	a, b := udpPair(t)
	client, _ := ecdh.X25519().GenerateKey(rand.Reader)
	gateway, _ := ecdh.X25519().GenerateKey(rand.Reader)
	ip4 := netip.MustParsePrefix("192.168.211.15/32")
	ip6 := netip.MustParsePrefix("fd37::2/128")
	remote := netip.MustParsePrefix("10.66.33.0/24")
	echo := netip.MustParseAddrPort("[fd37::1]:15877")
	server := tuntest.NewChannelTUN()
	peer, err := startWG(server.TUN(), &udpBind{socket: b, peer: a.LocalAddr().(*net.UDPAddr).AddrPort()}, gateway, client.PublicKey().Bytes(), []netip.Prefix{ip4, ip6})
	if err != nil {
		t.Fatal(err)
	}
	defer peer.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	plan := plan{addresses: []netip.Prefix{ip4, ip6}, routes: []netip.Prefix{remote, netip.PrefixFrom(echo.Addr(), 128)}, echo: echo, peerKey: gateway.PublicKey().Bytes()}
	link, err := establish(ctx, &udpBind{socket: a, peer: b.LocalAddr().(*net.UDPAddr).AddrPort()}, client, plan, "loopback-lab")
	if err != nil {
		t.Fatal(err)
	}
	inspect := func() {
		defer link.close()
		if link.info().Handshake == 0 {
			t.Fatal("unverified link")
		}
		path, err := ipCommand("route", "get", "10.66.33.5")
		if err != nil || !strings.Contains(string(path), link.name) {
			t.Fatal("missing split route")
		}
		routes, _ := ipCommand("route", "show", "default")
		if len(routes) != 0 {
			t.Fatal("installed a default route")
		}
		socket, err := net.Dial("udp4", "10.66.33.5:8081")
		if err != nil {
			t.Fatal(err)
		}
		defer socket.Close()
		if _, err := socket.Write([]byte("Waypoint test through TUN")); err != nil {
			t.Fatal(err)
		}
		haveEcho, havePacket := false, false
		for !haveEcho || !havePacket {
			select {
			case packet := <-server.Inbound:
				if len(packet) > 48 && packet[0]>>4 == 6 && bytes.Contains(packet, []byte("session_secret_hash")) {
					haveEcho = true
				}
				if len(packet) > 28 && packet[0]>>4 == 4 && bytes.HasSuffix(packet, []byte("Waypoint test through TUN")) {
					havePacket = true
				}
			case <-time.After(4 * time.Second):
				t.Fatalf("did not receive expected data (echo=%t, LAN=%t)", haveEcho, havePacket)
			}
		}
		if _, err := ipCommand("route", "add", "10.66.33.5/32", "dev", "lo", "table", "52"); err != nil {
			t.Fatal(err)
		}
		if err := link.verify(); err != errConflict {
			t.Fatalf("competing host route: %v", err)
		}
	}
	inspect()
	// The other connection's route must survive tunnel cleanup.
	if _, err := ipCommand("route", "del", "10.66.33.5/32", "dev", "lo", "table", "52"); err != nil {
		t.Fatal(err)
	}
	if _, err = net.InterfaceByName(link.name); err == nil {
		t.Fatal("stale tunnel after disconnect")
	}
	after, _ := ipCommand("route", "show")
	if !bytes.Equal(before, after) {
		t.Fatal("routes changed after disconnect")
	}
	v6, _ := ipCommand("-6", "route", "show")
	if bytes.Contains(v6, []byte("fd37:")) {
		t.Fatal("stale keepalive route")
	}
}

func TestIsolatedSilentPeerLeavesNoRoutes(t *testing.T) {
	requireIsolated(t)
	before, err := ipCommand("route", "show", "table", "all")
	if err != nil {
		t.Fatal(err)
	}
	a, b := udpPair(t)
	client, _ := ecdh.X25519().GenerateKey(rand.Reader)
	gateway, _ := ecdh.X25519().GenerateKey(rand.Reader)
	p := plan{addresses: []netip.Prefix{netip.MustParsePrefix("192.168.211.15/32")},
		routes: []netip.Prefix{netip.MustParsePrefix("192.168.0.0/24")}, peerKey: gateway.PublicKey().Bytes()}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	link, err := establish(ctx, &udpBind{socket: a, peer: b.LocalAddr().(*net.UDPAddr).AddrPort()}, client, p, "silent-peer")
	if link != nil {
		link.close()
		t.Fatal("connected without a gateway")
	}
	if err != errHandshake {
		t.Fatal("expected handshake failure", err)
	}
	if after, err := ipCommand("route", "show", "table", "all"); err != nil || !bytes.Equal(before, after) {
		t.Fatal("route table changed after failed handshake")
	}
	requireIsolated(t)
}
