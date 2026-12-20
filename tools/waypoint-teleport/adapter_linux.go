package main

import (
	"context"
	"encoding/json"
	"net/netip"
	"os"
	"os/exec"
	"time"

	"golang.zx2c4.com/wireguard/tun"
)

func ipCommand(args ...string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
	defer cancel()
	path := "/usr/sbin/ip"
	if _, err := os.Stat(path); err != nil {
		path = "/sbin/ip"
	}
	command := exec.CommandContext(ctx, path, args...)
	command.Env = []string{"LANG=C", "PATH=/usr/sbin:/usr/bin:/sbin:/bin"}
	return command.Output()
}

func routesFor(dev tun.Device) ([]routeRecord, error) {
	var name string
	if dev != nil {
		var err error
		name, err = dev.Name()
		if err != nil {
			return nil, errAdapter
		}
	}
	var out []routeRecord
	families := []string{"-4"}
	if _, err := os.Stat("/proc/sys/net/ipv6"); err == nil {
		families = append(families, "-6")
	}
	for _, family := range families {
		raw, err := ipCommand("-j", family, "route", "show", "table", "all")
		var rows []struct {
			Dst, Dev, Type string
			Table          any
		}
		if err != nil || json.Unmarshal(raw, &rows) != nil {
			return nil, errRoute
		}
		for _, row := range rows {
			// Policy-based VPNs can supersede the main table. Treat explicit
			// private destinations in other tables as conflicts, never as ownership.
			if row.Type == "broadcast" || row.Type == "throw" {
				continue
			}
			main := row.Table == nil || row.Table == "main" || row.Table == float64(254)
			p, err := netip.ParsePrefix(row.Dst)
			if err != nil {
				if addr, err := netip.ParseAddr(row.Dst); err == nil {
					p = netip.PrefixFrom(addr, addr.BitLen())
				}
			}
			if p.Bits() > 1 && p.Addr().IsPrivate() {
				out = append(out, routeRecord{p, main && dev != nil && row.Dev == name})
			}
		}
	}
	return out, nil
}

func createAdapter(name string, p plan) (tun.Device, error) {
	dev, err := tun.CreateTUN(name, tunnelMTU)
	if err != nil {
		return nil, errAdapter
	}
	for _, addr := range p.addresses {
		params := []string{"address", "add", addr.String(), "dev", name}
		if addr.Addr().Is6() {
			if _, err := os.Stat("/proc/sys/net/ipv6"); err != nil {
				continue
			}
			_ = os.WriteFile("/proc/sys/net/ipv6/conf/"+name+"/disable_ipv6", []byte("0\n"), 0o644)
			params = append(params, "nodad")
		}
		if _, err = ipCommand(params...); err != nil {
			dev.Close()
			return nil, errAdapter
		}
	}
	if _, err = ipCommand("link", "set", "dev", name, "up"); err != nil {
		dev.Close()
		return nil, errAdapter
	}
	return dev, nil
}

// Linux deletes routes bound to a transient TUN when its last handle closes.
func addRoutes(dev tun.Device, p plan) error {
	name, err := dev.Name()
	if err != nil {
		return errAdapter
	}
	for _, route := range p.routes {
		source := p.addresses[0].Addr()
		if route.Addr().Is6() {
			source = p.addresses[1].Addr()
		}
		if _, err = ipCommand("route", "add", route.String(), "dev", name, "src", source.String()); err != nil {
			return errRoute
		}
	}
	return nil
}

func setupScheduling() func() { return func() {} }
