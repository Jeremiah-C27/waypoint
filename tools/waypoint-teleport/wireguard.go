package main

import (
	"bytes"
	"context"
	"crypto/ecdh"
	"encoding/base64"
	"encoding/binary"
	"fmt"
	"net"
	"net/netip"
	"slices"
	"strconv"
	"sync/atomic"
	"time"

	"github.com/pion/stun/v3"
	"golang.zx2c4.com/wireguard/conn"
	"golang.zx2c4.com/wireguard/device"
	"golang.zx2c4.com/wireguard/tun"
)

// Only these aggregate counts cross the worker boundary on failure.
type handshakeReport struct {
	Sent        uint32 `json:"sent"`
	Replies     uint32 `json:"replies"`
	OtherPort   uint32 `json:"other_port"`
	Checks      uint32 `json:"checks"`
	ReadErrors  uint32 `json:"read_errors"`
	WriteErrors uint32 `json:"write_errors"`
}

type handshakeTrace struct {
	integrity                                                 stun.MessageIntegrity
	sent, replies, otherPort, checks, readErrors, writeErrors atomic.Uint32
}

func (h *handshakeTrace) report() handshakeReport {
	return handshakeReport{Sent: h.sent.Load(), Replies: h.replies.Load(), OtherPort: h.otherPort.Load(),
		Checks: h.checks.Load(), ReadErrors: h.readErrors.Load(), WriteErrors: h.writeErrors.Load()}
}

// Keep listening on the nominated socket. WireGuard authenticates a
// handshake response before it adopts the sender's port for transmission.
type udpBind struct {
	socket      *net.UDPConn
	peer        netip.AddrPort
	opened      atomic.Bool
	trace       atomic.Pointer[handshakeTrace]
	port        atomic.Uint32
	early       []byte
	earlySource netip.AddrPort
}

func (b *udpBind) Open(port uint16) ([]conn.ReceiveFunc, uint16, error) {
	local := b.socket.LocalAddr().(*net.UDPAddr).AddrPort().Port()
	if port != 0 && port != local || !b.opened.CompareAndSwap(false, true) {
		return nil, 0, conn.ErrBindAlreadyOpen
	}
	return []conn.ReceiveFunc{b.receive}, local, nil
}

// Adapter installation can take several seconds on Windows. Answer the
// nominated gateway's authenticated connectivity checks during that gap.
// Join the reader and remove its deadline before WireGuard owns the socket.
func (b *udpBind) duringSetup() func() {
	if b.trace.Load() == nil {
		return func() {}
	}
	done := make(chan struct{})
	go func() {
		defer close(done)
		buf := make([]byte, 65535)
		sizes := []int{0}
		eps := make([]conn.Endpoint, 1)
		if n, err := b.receive([][]byte{buf}, sizes, eps); err == nil && n == 1 {
			b.early = buf[:sizes[0]]
			b.earlySource = eps[0].(*conn.StdNetEndpoint).AddrPort
		}
	}()
	return func() {
		b.socket.SetReadDeadline(time.Now())
		<-done
		b.socket.SetReadDeadline(time.Time{})
	}
}

func (b *udpBind) receive(bufs [][]byte, sizes []int, eps []conn.Endpoint) (int, error) {
	if b.early != nil {
		sizes[0] = copy(bufs[0], b.early)
		eps[0] = &conn.StdNetEndpoint{AddrPort: b.earlySource}
		b.early = nil
		return 1, nil
	}
	for {
		n, src, err := b.socket.ReadFromUDPAddrPort(bufs[0])
		trace := b.trace.Load()
		if err != nil {
			if e, timeout := err.(net.Error); trace != nil && (!timeout || !e.Timeout()) {
				trace.readErrors.Add(1)
			}
			return 0, err
		}
		if n < 4 || src.Addr() != b.peer.Addr() || src.Port() == 0 {
			continue
		}
		data := bufs[0][:n]
		// The gateway can retransmit its final STUN check during adapter setup.
		if trace != nil && src == b.peer && data[0] == 0 && stun.IsMessage(data) {
			req := &stun.Message{Raw: data}
			if req.Decode() == nil && req.Type == stun.BindingRequest && trace.integrity.Check(req) == nil {
				trace.checks.Add(1)
				if err := answerBinding(b.socket, src, req.TransactionID, trace.integrity); err != nil {
					trace.writeErrors.Add(1)
				}
			}
			continue
		}
		response := n == device.MessageResponseSize && binary.LittleEndian.Uint32(data) == device.MessageResponseType
		if src != b.peer && uint32(src.Port()) != b.port.Load() && !response {
			continue
		}
		if response && trace != nil {
			trace.replies.Add(1)
			if src != b.peer {
				trace.otherPort.Add(1)
			}
		}
		sizes[0] = n
		eps[0] = &conn.StdNetEndpoint{AddrPort: src}
		return 1, nil
	}
}

func (b *udpBind) Send(bufs [][]byte, ep conn.Endpoint) error {
	dst, ok := ep.(*conn.StdNetEndpoint)
	if !ok || dst == nil || dst.Addr() != b.peer.Addr() || dst.Port() == 0 {
		return conn.ErrWrongEndpointType
	}
	// Never change the destination in receive. Only WireGuard can select
	// the endpoint after verifying the peer's response.
	b.port.Store(uint32(dst.Port()))
	for _, data := range bufs {
		_, err := b.socket.WriteToUDPAddrPort(data, dst.AddrPort)
		if h := b.trace.Load(); h != nil {
			if err != nil {
				h.writeErrors.Add(1)
			} else if len(data) == device.MessageInitiationSize && binary.LittleEndian.Uint32(data) == device.MessageInitiationType {
				h.sent.Add(1)
			}
		}
		if err != nil {
			return err
		}
	}
	return nil
}
func (b *udpBind) ParseEndpoint(s string) (conn.Endpoint, error) {
	if s != b.peer.String() {
		return nil, conn.ErrWrongEndpointType
	}
	return &conn.StdNetEndpoint{AddrPort: b.peer}, nil
}
func (b *udpBind) BatchSize() int       { return 1 }
func (b *udpBind) SetMark(uint32) error { return nil }
func (b *udpBind) Close() error {
	// BindUpdate closes any previous receive loop before its first Open.
	if b.opened.Load() {
		return b.socket.Close()
	}
	return nil
}

type plan struct {
	addresses []netip.Prefix
	routes    []netip.Prefix
	echo      netip.AddrPort
	peerKey   []byte
}

func parseAddress(value string) netip.Addr {
	if addr, err := netip.ParseAddr(value); err == nil {
		return addr
	}
	prefix, _ := netip.ParsePrefix(value)
	return prefix.Addr()
}

func tunnelPlan(n negotiation, peer netip.AddrPort, routes, home []netip.Prefix) (plan, error) {
	server := n.Server
	key, err := base64.StdEncoding.Strict().DecodeString(server.Key)
	ip := parseAddress(n.IP)
	if err != nil || len(key) != 32 || !ip.Is4() || !ip.IsPrivate() || len(routes) == 0 || !validEndpoint(peer) {
		return plan{}, errProtocol
	}
	address := netip.PrefixFrom(ip, 32)
	if overlaps(address, home) || overlaps(address, routes) || overlaps(netip.PrefixFrom(peer.Addr(), 32), routes) {
		return plan{}, errConflict
	}
	p := plan{addresses: []netip.Prefix{address}, routes: slices.Clone(routes), peerKey: key}
	if server.Echo != "" || server.EchoPort != 0 {
		src, dst := parseAddress(server.Tunnel), parseAddress(server.Echo)
		if !src.Is6() || !dst.Is6() || !src.IsPrivate() || !dst.IsPrivate() || src == dst || server.EchoPort == 0 || src.Zone() != "" || dst.Zone() != "" {
			return plan{}, errProtocol
		}
		local, remote := netip.PrefixFrom(src, 128), netip.PrefixFrom(dst, 128)
		if overlaps(local, home) || overlaps(remote, home) {
			return plan{}, errConflict
		}
		p.addresses = append(p.addresses, local)
		p.routes = append(p.routes, remote)
		p.echo = netip.AddrPortFrom(dst, server.EchoPort)
	}
	return p, nil
}

func startWG(adapter tun.Device, bind *udpBind, key *ecdh.PrivateKey, peerKey []byte, routes []netip.Prefix) (*device.Device, error) {
	// Verify that this is an X25519 peer before changing the adapter.
	pub, err := ecdh.X25519().NewPublicKey(peerKey)
	if err != nil {
		adapter.Close()
		return nil, errProtocol
	}
	shared, err := key.ECDH(pub)
	if err != nil {
		adapter.Close()
		return nil, errProtocol
	}
	clear(shared)
	tunnel := device.NewDevice(adapter, bind, device.NewLogger(device.LogLevelSilent, ""))
	var config bytes.Buffer
	raw := key.Bytes()
	fmt.Fprintf(&config, "private_key=%x\npublic_key=%x\nendpoint=%s\npersistent_keepalive_interval=10\n", raw, peerKey, bind.peer)
	clear(raw)
	for _, route := range routes {
		fmt.Fprintf(&config, "allowed_ip=%s\n", route)
	}
	defer clear(config.Bytes())
	if tunnel.IpcSetOperation(bytes.NewReader(config.Bytes())) != nil || tunnel.Up() != nil {
		tunnel.Close()
		return nil, errAdapter
	}
	return tunnel, nil
}

type counters struct {
	Handshake int64  `json:"handshake"`
	Sent      uint64 `json:"sent"`
	Received  uint64 `json:"received"`
}

// Discard every configuration line except the three numeric counters.
// Never return or log the library's raw configuration.
func (c *counters) Write(data []byte) (int, error) {
	for line := range bytes.SplitSeq(data, []byte("\n")) {
		field, value, ok := bytes.Cut(line, []byte("="))
		if !ok {
			continue
		}
		switch string(field) {
		case "last_handshake_time_sec":
			c.Handshake, _ = strconv.ParseInt(string(value), 10, 64)
		case "tx_bytes":
			c.Sent, _ = strconv.ParseUint(string(value), 10, 64)
		case "rx_bytes":
			c.Received, _ = strconv.ParseUint(string(value), 10, 64)
		}
	}
	return len(data), nil
}
func measure(dev *device.Device) counters {
	var stats counters
	if dev.IpcGetOperation(&stats) != nil {
		return counters{}
	}
	return stats
}
func waitHandshake(ctx context.Context, dev *device.Device) bool {
	ctx, cancel := context.WithTimeout(ctx, 25*time.Second)
	defer cancel()
	for ctx.Err() == nil {
		if measure(dev).Handshake > 0 {
			return true
		}
		select {
		case <-dev.Wait():
			return false
		default:
		}
		if !pause(ctx, 100*time.Millisecond) {
			break
		}
	}
	return false
}
