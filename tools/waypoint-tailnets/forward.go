package main

import (
	"context"
	"errors"
	"io"
	"net"
	"net/netip"
	"sync"
	"time"

	"tailscale.com/tsnet"
)

type forward struct {
	path            binding
	renew           func() bool
	healthy         func() bool
	done            <-chan struct{}
	Local, Port     uint16
	Service, Target string
	stop            context.CancelFunc
}

func open(node *tsnet.Server, addr netip.Addr, service string, port uint16, allowed func(context.Context) bool) (*forward, error) {
	udp := false
	switch service {
	case "Proxmox", "HTTP", "HTTPS", "RDP", "SSH":
	case "SNMP", "IPMI":
		udp = true
	default:
		return nil, errors.New("Unknown service.")
	}
	if port == 0 {
		return nil, errors.New("Choose a valid service port.")
	}
	dst := netip.AddrPortFrom(addr, port)
	// Server.Dial may fall back to the OS if a route disappears. Use only
	// the embedded stack, even if the system has a route for this same IP.
	d := node.Sys().Dialer.Get()
	if !d.UseNetstackForIP(addr) {
		return nil, errors.New("This node has no active route for the address.")
	}
	dial := func(ctx context.Context) (net.Conn, error) {
		ctx, cancel := context.WithTimeout(ctx, 12*time.Second)
		defer cancel()
		if !allowed(ctx) || !d.UseNetstackForIP(addr) {
			return nil, errors.New("route withdrawn")
		}
		if udp {
			return d.NetstackDialUDP(ctx, dst)
		}
		return d.NetstackDialTCP(ctx, dst)
	}
	f := &forward{Target: addr.String(), Service: service, Port: port}
	ctx, cancel := context.WithCancel(context.Background())
	f.healthy = func() bool { return d.UseNetstackForIP(addr) }
	f.done = ctx.Done()
	supervise := func(socket io.Closer, serve func()) {
		closeListener := sync.OnceFunc(func() { cancel(); socket.Close() })
		f.stop = closeListener
		go func() { defer closeListener(); serve() }()
	}
	if udp {
		sock, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
		if err == nil {
			f.Local = uint16(sock.LocalAddr().(*net.UDPAddr).Port)
			supervise(sock, func() { serveUDP(ctx, sock, dial) })
			return f, nil
		}
	} else {
		ln, err := net.Listen("tcp4", "127.0.0.1:0")
		if err == nil {
			f.Local = uint16(ln.Addr().(*net.TCPAddr).Port)
			supervise(ln, func() { serveTCP(ctx, ln, dial) })
			return f, nil
		}
	}
	cancel()
	return nil, errors.New("Could not reserve a local port.")
}

type dialer func(context.Context) (net.Conn, error)

func serveTCP(ctx context.Context, ln net.Listener, dial dialer) {
	limit := make(chan struct{}, 32)
	for {
		c, e := ln.Accept()
		if e != nil {
			return
		}
		select {
		case limit <- struct{}{}:
		default:
			c.Close()
			continue
		}
		go func() {
			defer func() { <-limit; c.Close() }()
			remote, e := dial(ctx)
			if e != nil {
				return
			}
			defer remote.Close()
			stop := context.AfterFunc(ctx, func() { remote.Close(); c.Close() })
			defer stop()
			done := make(chan struct{}, 2)
			pump := func(to, from net.Conn) { io.Copy(to, from); done <- struct{}{} }
			go pump(c, remote)
			go pump(remote, c)
			<-done
		}()
	}
}

// A separate socket per local source keeps responses with the right manager.
func serveUDP(ctx context.Context, sock *net.UDPConn, dial dialer) {
	var mu sync.Mutex
	sessions := map[netip.AddrPort]net.Conn{}
	buf := make([]byte, 65535)
	for {
		n, src, err := sock.ReadFromUDPAddrPort(buf)
		if err != nil {
			return
		}
		mu.Lock()
		c := sessions[src]
		full := len(sessions) >= 16
		mu.Unlock()
		if c == nil {
			if full {
				continue
			}
			c, err = dial(ctx)
			if err != nil {
				continue
			}
			mu.Lock()
			sessions[src] = c
			mu.Unlock()
			go func() {
				defer func() { mu.Lock(); delete(sessions, src); mu.Unlock(); c.Close() }()
				stop := context.AfterFunc(ctx, func() { c.Close() })
				defer stop()
				data := make([]byte, 65535)
				for {
					c.SetReadDeadline(time.Now().Add(60 * time.Second))
					n, e := c.Read(data)
					if e != nil {
						return
					}
					if _, e = sock.WriteToUDPAddrPort(data[:n], src); e != nil {
						return
					}
				}
			}()
		}
		c.Write(buf[:n])
	}
}
