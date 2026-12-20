package main

import (
	"context"
	"encoding/json"
	"io"
	"net"
	"net/netip"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/tsnet"
	"time"
)

const inventoryPort = 47382

type inventoryResult struct {
	RequestID uint64
	RouterID  string
	Inventory string
	Router    string
	Hosts     []netip.Addr
	Problem   string
}

func ownsSubnet(st *ipnstate.Status, router netip.Addr, subnet netip.Prefix, id string) bool {
	if !subnet.IsValid() || !subnet.Addr().Is4() || !subnet.Addr().IsPrivate() || subnet.Masked() != subnet || !subnetLast(subnet).IsPrivate() {
		return false
	}
	if st == nil || id == "" {
		return false
	}
	found := false
	for _, p := range st.Peer {
		if p == nil || p.PrimaryRoutes == nil {
			continue
		}
		for _, route := range p.PrimaryRoutes.All() {
			if route != subnet {
				continue
			}
			if string(p.ID) != id || !p.Online || p.Expired || len(p.TailscaleIPs) == 0 || p.TailscaleIPs[0] != router {
				return false
			}
			found = true
		}
	}
	return found
}
func subnetLast(p netip.Prefix) netip.Addr {
	a := p.Addr().As4()
	for bit := p.Bits(); bit < 32; bit++ {
		a[bit/8] |= 1 << (7 - bit%8)
	}
	return netip.AddrFrom4(a)
}

func readInventory(conn net.Conn, subnet netip.Prefix) ([]netip.Addr, bool) {
	defer conn.Close()
	conn.SetDeadline(time.Now().Add(3 * time.Second))
	if _, err := io.WriteString(conn, subnet.String()+"\n"); err != nil {
		return nil, false
	}
	var rows []netip.Addr
	if json.NewDecoder(io.LimitReader(conn, 65536)).Decode(&rows) != nil || rows == nil || len(rows) > 2048 {
		return nil, false
	}
	for _, ip := range rows {
		if !subnet.Contains(ip) || !ip.IsPrivate() {
			return nil, false
		}
	}
	return rows, true
}

func fetchInventory(node *tsnet.Server, router netip.Addr, subnet netip.Prefix) inventoryResult {
	result := inventoryResult{Inventory: subnet.String(), Router: router.String(), Problem: "No inventory response. Check the router helper and tailnet access to TCP 47382."}
	d := node.Sys().Dialer.Get()
	if !d.UseNetstackForIP(router) {
		return result
	}
	ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
	defer cancel()
	conn, err := d.NetstackDialTCP(ctx, netip.AddrPortFrom(router, inventoryPort))
	if err != nil {
		return result
	}
	if rows, ok := readInventory(conn, subnet); ok {
		result.Hosts = rows
		result.Problem = ""
	}
	return result
}
