package main

import (
	"bytes"
	"context"
	"gvisor.dev/gvisor/pkg/buffer"
	"gvisor.dev/gvisor/pkg/tcpip"
	"gvisor.dev/gvisor/pkg/tcpip/adapters/gonet"
	"gvisor.dev/gvisor/pkg/tcpip/header"
	"gvisor.dev/gvisor/pkg/tcpip/link/channel"
	"gvisor.dev/gvisor/pkg/tcpip/network/ipv4"
	"gvisor.dev/gvisor/pkg/tcpip/stack"
	"gvisor.dev/gvisor/pkg/tcpip/transport/tcp"
	"io"
	"net"
	"net/netip"
	"tailscale.com/net/packet"
	"testing"
	"time"
)

func TestHostPingRequiresReply(t *testing.T) {
	local := netip.MustParseAddr("169.254.7.1")
	host := netip.MustParseAddr("10.0.0.3")
	ch := make(chan []byte, 3)
	answers := make(chan bool, 2)
	b := bridge{local: local, host: host, send: func(d []byte) { ch <- append([]byte(nil), d...) }, ping: func(context.Context) bool { return <-answers }}
	feed := b.start(t.Context())
	h := packet.ICMP4Header{IP4Header: packet.IP4Header{Src: local, Dst: host}, Type: packet.ICMP4EchoRequest}
	data := []byte{1, 2, 3, 4, 5, 6}
	feed(packet.Generate(h, data))
	answers <- false
	select {
	case <-ch:
		t.Fatal("false positive")
	case <-time.After(100 * time.Millisecond):
	}
	feed(packet.Generate(h, data))
	answers <- true
	select {
	case r := <-ch:
		if r[20] != 0 || !bytes.Equal(r[24:], data) || !bytes.Equal(r[12:16], host.AsSlice()) {
			t.Fatal("bad echo reply")
		}
	case <-time.After(time.Second):
		t.Fatal("no reply")
	}
}
func TestHostTCP8006(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	local := netip.MustParseAddr("169.254.7.1")
	host := netip.MustParseAddr("10.0.0.3")
	ep := channel.New(256, 1280, "")
	s := stack.New(stack.Options{NetworkProtocols: []stack.NetworkProtocolFactory{ipv4.NewProtocol}, TransportProtocols: []stack.TransportProtocolFactory{tcp.NewProtocol}})
	defer s.Close()
	if s.CreateNIC(1, ep) != nil || s.AddProtocolAddress(1, tcpip.ProtocolAddress{Protocol: ipv4.ProtocolNumber, AddressWithPrefix: tcpip.AddrFromSlice(local.AsSlice()).WithPrefix()}, stack.AddressProperties{}) != nil {
		t.Fatal("client")
	}
	s.AddRoute(tcpip.Route{Destination: header.IPv4EmptySubnet, NIC: 1})
	b := bridge{local: local, host: host, send: func(d []byte) {
		pkt := stack.NewPacketBuffer(stack.PacketBufferOptions{Payload: buffer.MakeWithData(append([]byte(nil), d...))})
		ep.InjectInbound(ipv4.ProtocolNumber, pkt)
		pkt.DecRef()
	}, dial: func(_ context.Context, port uint16) (net.Conn, error) {
		if port != 8006 {
			return nil, io.EOF
		}
		a, b := net.Pipe()
		go func() { defer b.Close(); io.Copy(b, b) }()
		return a, nil
	}}
	feed := b.start(ctx)
	go func() {
		for {
			p := ep.ReadContext(ctx)
			if p == nil {
				return
			}
			v := p.ToView()
			feed(v.AsSlice())
			v.Release()
			p.DecRef()
		}
	}()
	conn, e := gonet.DialContextTCP(ctx, s, tcpip.FullAddress{NIC: 1, Addr: tcpip.AddrFromSlice(host.AsSlice()), Port: 8006}, ipv4.ProtocolNumber)
	if e != nil {
		t.Fatal(e)
	}
	defer conn.Close()
	conn.SetDeadline(time.Now().Add(2 * time.Second))
	io.WriteString(conn, "cluster")
	v := make([]byte, 7)
	if _, e := io.ReadFull(conn, v); e != nil || string(v) != "cluster" {
		t.Fatal(e, string(v))
	}
}
