package main

import (
	"crypto/sha256"
	"encoding/hex"
	"io"
	"net/netip"
	"os"
	"path/filepath"
	"time"

	"context"
	"crypto/rand"
	"errors"
	"fmt"
	"github.com/tailscale/wireguard-go/tun"
	"golang.org/x/sys/windows"
	"golang.zx2c4.com/wireguard/windows/tunnel/winipcfg"
	"net"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
)

const wintunHash = "e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce"

func holdDriver() (*os.File, error) {
	self, err := os.Executable()
	if err != nil {
		return nil, errDriver
	}
	name := filepath.Join(filepath.Dir(self), "wintun.dll")
	path, err := windows.UTF16PtrFromString(name)
	if err != nil {
		return nil, errDriver
	}
	handle, err := windows.CreateFile(path, windows.GENERIC_READ, windows.FILE_SHARE_READ, nil, windows.OPEN_EXISTING, windows.FILE_FLAG_OPEN_REPARSE_POINT, 0)
	if err != nil {
		return nil, errDriver
	}
	f := os.NewFile(uintptr(handle), name)
	h := sha256.New()
	if n, err := io.Copy(h, io.LimitReader(f, 427553)); err != nil || n != 427552 || hex.EncodeToString(h.Sum(nil)) != wintunHash {
		f.Close()
		return nil, errDriver
	}
	return f, nil
}

var errDriver = errors.New("Extract the original wintun.dll beside Waypoint.")

func hostRoute(node *tsnet.Server, host netip.Addr, allowed func(context.Context) bool) (*forward, error) {
	if !windows.GetCurrentProcessToken().IsElevated() {
		return nil, errors.New("Restart Waypoint as administrator to add a Windows host route.")
	}
	driver, e := holdDriver()
	if e != nil {
		return nil, e
	}
	defer driver.Close()
	d := node.Sys().Dialer.Get()
	if !host.Is4() || !host.IsPrivate() || !d.UseNetstackForIP(host) {
		return nil, errors.New("Choose an IPv4 host on an active private subnet route.")
	}
	rows, e := winipcfg.GetIPForwardTable2(windows.AF_INET)
	if e != nil {
		return nil, errors.New("Cannot check Windows routes.")
	}
	for i := range rows {
		p := rows[i].DestinationPrefix.Prefix()
		if p.Bits() > 0 && p.Addr().IsPrivate() && p.Contains(host) {
			return nil, errors.New("Windows already has a route to this host. Use an isolated shortcut to avoid conflicts.")
		}
	}
	var id [6]byte
	rand.Read(id[:])
	local := netip.AddrFrom4([4]byte{169, 254, 1 + id[0]%254, 1 + id[1]%254})
	dev, e := tun.CreateTUN(fmt.Sprintf("Waypoint-%x", id), 1280)
	if e != nil {
		return nil, errors.New("Windows could not create a temporary Wintun adapter.")
	}
	luid := winipcfg.LUID(dev.(*tun.NativeTun).LUID())
	row, e := luid.IPInterface(windows.AF_INET)
	for retry := 0; e != nil && retry < 20; retry++ {
		time.Sleep(100 * time.Millisecond)
		row, e = luid.IPInterface(windows.AF_INET)
	}
	if e == nil {
		row.NLMTU = 1280
		row.DadTransmits = 0
		row.SitePrefixLength = 0
		e = row.Set()
	}
	if e != nil || luid.AddIPAddress(netip.PrefixFrom(local, 32)) != nil {
		dev.Close()
		return nil, errors.New("Windows rejected the host adapter address.")
	}
	lc, e := node.LocalClient()
	if e != nil {
		dev.Close()
		return nil, errors.New("The Tailscale account stopped during setup.")
	}
	ctx, stop := context.WithCancel(context.Background())
	b := bridge{local: local, host: host, send: func(data []byte) { dev.Write([][]byte{data}, 0) },
		ping: func(c context.Context) bool {
			if !allowed(c) || !d.UseNetstackForIP(host) {
				return false
			}
			r, e := lc.Ping(c, host, tailcfg.PingICMP)
			return e == nil && r != nil && r.Err == "" && r.NodeIP == host.String()
		},
		dial: func(c context.Context, port uint16) (net.Conn, error) {
			c, cancel := context.WithTimeout(c, 10*time.Second)
			defer cancel()
			if !allowed(c) || !d.UseNetstackForIP(host) {
				return nil, errors.New("route withdrawn")
			}
			return d.NetstackDialTCP(c, netip.AddrPortFrom(host, port))
		}}
	feed := b.start(ctx)
	route, nextHop := netip.PrefixFrom(host, 32), netip.IPv4Unspecified()
	if feed == nil || luid.AddRoute(route, nextHop, 5) != nil {
		stop()
		dev.Close()
		return nil, errors.New("Could not add the Windows host route.")
	}
	// Delete only our exact route on this adapter, including on a failed
	// post-install check. Adapter teardown is the final fallback.
	remove := func() { _ = luid.DeleteRoute(route, nextHop); dev.Close() }
	healthy := func() bool {
		if !d.UseNetstackForIP(host) {
			return false
		}
		table, err := winipcfg.GetIPForwardTable2(windows.AF_INET)
		if err != nil {
			return false
		}
		owned := false
		for i := range table {
			r := &table[i]
			p := r.DestinationPrefix.Prefix()
			if p.Bits() <= 0 || !p.Addr().IsPrivate() || !p.Contains(host) {
				continue
			}
			if r.InterfaceLUID != luid || p.Bits() != 32 || owned {
				return false
			}
			owned = true
		}
		return owned
	}
	if !healthy() {
		stop()
		remove()
		return nil, errors.New("The Windows route changed during setup. Check other VPNs and local networks.")
	}
	closed := make(chan struct{})
	context.AfterFunc(ctx, func() { remove(); close(closed) })
	go func() {
		defer stop()
		slab := make([]byte, 65536+2*tun.ReadPacketSpacing)
		pkts := make([]tun.ReadPacket, 1)
		for {
			n, e := dev.Read(slab, pkts)
			if e != nil {
				return
			}
			if n == 1 {
				p := pkts[0]
				feed(slab[p.Offset : p.Offset+p.Size])
			}
		}
	}()
	return &forward{Service: "Windows", Target: host.String(), Port: 8006, healthy: healthy, stop: func() { stop(); <-closed }, done: ctx.Done()}, nil
}
