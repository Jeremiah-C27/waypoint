package main

import (
	"context"
	"crypto/ecdh"
	"crypto/rand"
	"encoding/base64"
	"net"
	"net/netip"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/pion/stun/v3"
)

func validEndpoint(ep netip.AddrPort) bool {
	return ep.IsValid() && ep.Addr().Is4() && ep.Addr().IsGlobalUnicast() && ep.Port() != 0
}

func endpoints(candidates []candidate) []netip.AddrPort {
	var list []netip.AddrPort
	for _, kind := range []string{"reflex", "iface"} {
		for _, c := range candidates {
			if c.Type != kind {
				continue
			}
			ep, err := netip.ParseAddrPort(c.Addr)
			if err == nil && validEndpoint(ep) && !slices.Contains(list, ep) {
				list = append(list, ep)
				if len(list) == 16 {
					return list
				}
			}
		}
	}
	return list
}

const stunAttempts = 3

// Pass only distinct UDP STUN endpoints to the adapter, never credentials
// or the original URI query. Keep one socket and a single retry budget.
func stunURLs(servers []iceServer) []iceServer {
	var urls []string
	for _, server := range servers {
		for _, u := range server.URLs {
			name, found := strings.CutPrefix(u, "stun:")
			if !found || len(u) > 512 {
				continue
			}
			name, query, _ := strings.Cut(strings.TrimPrefix(name, "//"), "?")
			if query != "" && !strings.EqualFold(query, "transport=udp") {
				continue
			}
			if !strings.Contains(name, ":") {
				name += ":3478"
			}
			host, p, err := net.SplitHostPort(name)
			if err != nil || host == "" || strings.ContainsAny(host, "@/:#% \\\t\r\n") {
				continue
			}
			port, err := strconv.ParseUint(p, 10, 16)
			if err != nil || port == 0 {
				continue
			}
			address := "stun:" + net.JoinHostPort(strings.ToLower(host), strconv.Itoa(int(port)))
			if !slices.Contains(urls, address) {
				urls = append(urls, address)
			}
			if len(urls) == stunAttempts {
				return []iceServer{{URLs: urls}}
			}
		}
	}
	if len(urls) == 0 {
		return nil
	}
	return []iceServer{{URLs: urls}}
}

func stunServer(ctx context.Context, url string) (netip.AddrPort, bool) {
	host, p, err := net.SplitHostPort(strings.TrimPrefix(url, "stun:"))
	if err != nil {
		return netip.AddrPort{}, false
	}
	port, err := strconv.ParseUint(p, 10, 16)
	if err != nil {
		return netip.AddrPort{}, false
	}
	ips, err := net.DefaultResolver.LookupNetIP(ctx, "ip4", host)
	if err == nil {
		for _, ip := range ips {
			ep := netip.AddrPortFrom(ip.Unmap(), uint16(port))
			if validEndpoint(ep) && !ep.Addr().IsPrivate() {
				return ep, true
			}
		}
	}
	return netip.AddrPort{}, false
}

func externalAddress(ctx context.Context, sock *net.UDPConn, servers []iceServer) (netip.AddrPort, bool) {
	ctx, cancel := context.WithTimeout(ctx, 3*time.Second)
	defer cancel()
	filtered := stunURLs(servers)
	if len(filtered) == 0 {
		return netip.AddrPort{}, false
	}
	urls := filtered[0].URLs
	end, _ := ctx.Deadline()
	defer sock.SetReadDeadline(time.Time{})
	var buf [2048]byte
	for attempt := 0; attempt < stunAttempts && ctx.Err() == nil; attempt++ {
		lookup, stop := context.WithTimeout(ctx, 400*time.Millisecond)
		server, ok := stunServer(lookup, urls[attempt%len(urls)])
		stop()
		if !ok || ctx.Err() != nil {
			continue
		}
		request, err := stun.Build(stun.TransactionID, stun.BindingRequest)
		if err != nil {
			return netip.AddrPort{}, false
		}
		if _, err = sock.WriteToUDPAddrPort(request.Raw, server); err != nil {
			continue
		}
		deadline := time.Now().Add(600 * time.Millisecond)
		if deadline.After(end) {
			deadline = end
		}
		sock.SetReadDeadline(deadline)
		// A late packet from the previous server must not consume this attempt.
		for ctx.Err() == nil && time.Now().Before(deadline) {
			n, src, err := sock.ReadFromUDPAddrPort(buf[:])
			if err != nil {
				break
			}
			if src != server {
				continue
			}
			msg := &stun.Message{Raw: buf[:n]}
			var mapped stun.XORMappedAddress
			if msg.Decode() != nil || msg.Type != stun.BindingSuccess || msg.TransactionID != request.TransactionID || mapped.GetFrom(msg) != nil || mapped.Port <= 0 || mapped.Port > 65535 {
				continue
			}
			if ip, ok := netip.AddrFromSlice(mapped.IP); ok {
				remote := netip.AddrPortFrom(ip.Unmap(), uint16(mapped.Port))
				if validEndpoint(remote) {
					return remote, true
				}
			}
		}
	}
	return netip.AddrPort{}, false
}

func prepareOffer(ctx context.Context, sock *net.UDPConn, servers []iceServer) (offer, *ecdh.PrivateKey, error) {
	key, err := ecdh.X25519().GenerateKey(rand.Reader)
	if err != nil {
		return offer{}, nil, errProtocol
	}
	var salt [16]byte
	rand.Read(salt[:])
	o := offer{Secret: base64.StdEncoding.EncodeToString(salt[:]), Key: base64.StdEncoding.EncodeToString(key.PublicKey().Bytes())}
	o.Peers.Servers = servers
	if ep, ok := externalAddress(ctx, sock, servers); ok {
		o.Peers.Candidates = append(o.Peers.Candidates, candidate{"reflex", ep.String()})
	}
	port := sock.LocalAddr().(*net.UDPAddr).AddrPort().Port()
	addrs, err := net.InterfaceAddrs()
	if err != nil {
		return offer{}, nil, errNat
	}
	for _, a := range addrs {
		p, err := netip.ParsePrefix(a.String())
		if err != nil || !p.Addr().Is4() || !p.Addr().IsGlobalUnicast() {
			continue
		}
		addr := netip.AddrPortFrom(p.Addr(), port)
		o.Peers.Candidates = append(o.Peers.Candidates, candidate{"iface", addr.String()})
		if len(o.Peers.Candidates) >= 16 {
			break
		}
	}
	if len(o.Peers.Candidates) == 0 {
		return offer{}, nil, errNat
	}
	return o, key, nil
}

type gatewayPath struct {
	endpoint        netip.AddrPort
	reciprocal      bool
	changedEndpoint bool
}

// Keep the same UDP socket through STUN and WireGuard. A response has to
// match a fresh transaction, the peer and this connection's integrity key.
func nominate(ctx context.Context, sock *net.UDPConn, targets []netip.AddrPort, secret string) (gatewayPath, error) {
	if len(targets) == 0 || secret == "" {
		return gatewayPath{}, errNat
	}
	ctx, cancel := context.WithTimeout(ctx, 12*time.Second)
	defer cancel()
	defer sock.SetReadDeadline(time.Time{})
	integrity := stun.NewShortTermIntegrity(secret)
	pending := map[[stun.TransactionIDSize]byte]netip.AddrPort{}
	// A gateway can acknowledge our probe on one socket but send its
	// own authenticated checks (and WireGuard) from another. Wait for
	// both directions before handing the socket to WireGuard.
	var confirmed, active netip.AddrPort
	var fallback time.Time
	var buf [2048]byte
	for ctx.Err() == nil {
		if confirmed.IsValid() && !time.Now().Before(fallback) {
			// Retain support for peers that only answer binding requests.
			return gatewayPath{endpoint: confirmed}, nil
		}
		for _, ep := range targets {
			req, err := stun.Build(stun.TransactionID, stun.BindingRequest, integrity)
			if err != nil {
				return gatewayPath{}, errNat
			}
			if _, err = sock.WriteToUDPAddrPort(req.Raw, ep); err == nil {
				pending[req.TransactionID] = ep
			}
		}
		until := time.Now().Add(350 * time.Millisecond)
		if end, ok := ctx.Deadline(); ok && end.Before(until) {
			until = end
		}
		sock.SetReadDeadline(until)
		for time.Now().Before(until) && ctx.Err() == nil {
			n, src, err := sock.ReadFromUDPAddrPort(buf[:])
			if err != nil {
				if e, ok := err.(net.Error); ok && e.Timeout() {
					break
				}
				return gatewayPath{}, errNat
			}
			msg := &stun.Message{Raw: buf[:n]}
			if !stun.IsMessage(msg.Raw) || msg.Decode() != nil || integrity.Check(msg) != nil {
				continue
			}
			switch msg.Type {
			case stun.BindingRequest:
				if !slices.Contains(targets, src) {
					if !validEndpoint(src) || len(targets) >= 20 {
						continue
					}
					targets = append(targets, src)
				}
				if answerBinding(sock, src, msg.TransactionID, integrity) == nil {
					active = src
				}
			case stun.BindingSuccess:
				if pending[msg.TransactionID] == src && !confirmed.IsValid() {
					confirmed = src
					fallback = time.Now().Add(1500 * time.Millisecond)
				}
			}
			if confirmed.IsValid() && active.IsValid() {
				return gatewayPath{endpoint: active, reciprocal: true, changedEndpoint: active != confirmed}, nil
			}
		}
	}
	return gatewayPath{}, errNat
}

func answerBinding(sock *net.UDPConn, src netip.AddrPort, id [stun.TransactionIDSize]byte, integrity stun.MessageIntegrity) error {
	mapped := stun.XORMappedAddress{IP: src.Addr().AsSlice(), Port: int(src.Port())}
	resp, err := stun.Build(stun.NewTransactionIDSetter(id), stun.BindingSuccess, mapped, integrity)
	if err != nil {
		return err
	}
	_, err = sock.WriteToUDPAddrPort(resp.Raw, src)
	return err
}
