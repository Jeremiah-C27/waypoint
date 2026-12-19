package main

import (
	"context"
	"gvisor.dev/gvisor/pkg/buffer"
	"gvisor.dev/gvisor/pkg/tcpip"
	"gvisor.dev/gvisor/pkg/tcpip/adapters/gonet"
	"gvisor.dev/gvisor/pkg/tcpip/header"
	"gvisor.dev/gvisor/pkg/tcpip/link/channel"
	"gvisor.dev/gvisor/pkg/tcpip/network/ipv4"
	"gvisor.dev/gvisor/pkg/tcpip/stack"
	"gvisor.dev/gvisor/pkg/tcpip/transport/tcp"
	"gvisor.dev/gvisor/pkg/waiter"
	"io"
	"net"
	"net/netip"
	"tailscale.com/net/packet"
	"time"
)

// A host bridge terminates local TCP in userspace. Only its one selected
// destination is dialed, through the account's embedded Tailscale stack.
type bridge struct {
	local, host netip.Addr
	send        func([]byte)
	ping        func(context.Context) bool
	dial        func(context.Context, uint16) (net.Conn, error)
}

func (b bridge) start(ctx context.Context) func([]byte) {
	ep := channel.New(256, 1280, "")
	s := stack.New(stack.Options{NetworkProtocols: []stack.NetworkProtocolFactory{ipv4.NewProtocol}, TransportProtocols: []stack.TransportProtocolFactory{tcp.NewProtocol}})
	if s.CreateNIC(1, ep) != nil || s.AddProtocolAddress(1, tcpip.ProtocolAddress{Protocol: ipv4.ProtocolNumber, AddressWithPrefix: tcpip.AddrFromSlice(b.host.AsSlice()).WithPrefix()}, stack.AddressProperties{}) != nil {
		s.Close()
		return nil
	}
	s.AddRoute(tcpip.Route{Destination: header.IPv4EmptySubnet, NIC: 1})
	f := tcp.NewForwarder(s, 0, 64, func(r *tcp.ForwarderRequest) {
		remote, err := b.dial(ctx, r.ID().LocalPort)
		if err != nil {
			r.Complete(true)
			return
		}
		defer remote.Close()
		var wq waiter.Queue
		endpoint, e := r.CreateEndpoint(&wq)
		r.Complete(e != nil)
		if e != nil {
			return
		}
		client := gonet.NewTCPConn(&wq, endpoint)
		defer client.Close()
		done := make(chan struct{}, 2)
		pump := func(dst, src net.Conn) { io.Copy(dst, src); done <- struct{}{} }
		go pump(client, remote)
		go pump(remote, client)
		select {
		case <-ctx.Done():
		case <-done:
		}
	})
	s.SetTransportProtocolHandler(tcp.ProtocolNumber, f.HandlePacket)
	go func() {
		defer ep.Close()
		defer s.Close()
		for {
			pkt := ep.ReadContext(ctx)
			if pkt == nil {
				return
			}
			v := pkt.ToView()
			b.send(v.AsSlice())
			v.Release()
			pkt.DecRef()
		}
	}()
	slots := make(chan struct{}, 4)
	return func(raw []byte) {
		if ctx.Err() != nil || len(raw) < 20 || raw[0] != 0x45 {
			return
		}
		ip := header.IPv4(raw)
		if !ip.IsValid(len(raw)) || ip.TotalLength() != uint16(len(raw)) || ip.More() || ip.FragmentOffset() != 0 || ip.SourceAddress() != tcpip.AddrFromSlice(b.local.AsSlice()) || ip.DestinationAddress() != tcpip.AddrFromSlice(b.host.AsSlice()) {
			return
		}
		switch ip.Protocol() {
		case 6:
			pkt := stack.NewPacketBuffer(stack.PacketBufferOptions{Payload: buffer.MakeWithData(append([]byte(nil), raw...))})
			ep.InjectInbound(ipv4.ProtocolNumber, pkt)
			pkt.DecRef()
		case 1:
			if len(raw) < 28 || raw[20] != 8 || raw[21] != 0 {
				return
			}
			select {
			case slots <- struct{}{}:
			default:
				return
			}
			payload := append([]byte(nil), raw[24:]...)
			go func() {
				defer func() { <-slots }()
				timeout, cancel := context.WithTimeout(ctx, 3500*time.Millisecond)
				defer cancel()
				if b.ping(timeout) && ctx.Err() == nil {
					h := packet.ICMP4Header{IP4Header: packet.IP4Header{Src: b.host, Dst: b.local}, Type: packet.ICMP4EchoReply}
					b.send(packet.Generate(h, payload))
				}
			}()
		}
	}
}
