package main

import (
	"crypto/sha256"
	"encoding/hex"
	"io"
	"net/netip"
	"os"
	"path/filepath"
	"time"

	"golang.org/x/sys/windows"
	"golang.zx2c4.com/wireguard/tun"
	"golang.zx2c4.com/wireguard/windows/tunnel/winipcfg"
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

func routesFor(dev tun.Device) ([]routeRecord, error) {
	rows, err := winipcfg.GetIPForwardTable2(windows.AF_UNSPEC)
	if err != nil {
		return nil, errRoute
	}
	var luid winipcfg.LUID
	if dev != nil {
		luid = winipcfg.LUID(dev.(*tun.NativeTun).LUID())
	}
	var result []routeRecord
	for i := range rows {
		p := rows[i].DestinationPrefix.Prefix()
		if p.Bits() > 1 && p.Addr().IsPrivate() {
			result = append(result, routeRecord{p, dev != nil && rows[i].InterfaceLUID == luid})
		}
	}
	return result, nil
}

func createAdapter(name string, p plan) (tun.Device, error) {
	held, err := holdDriver()
	if err != nil {
		return nil, err
	}
	defer held.Close()
	dev, err := tun.CreateTUN(name, tunnelMTU)
	if err != nil {
		return nil, errAdapter
	}
	luid := winipcfg.LUID(dev.(*tun.NativeTun).LUID())
	for _, addr := range p.addresses {
		family := winipcfg.AddressFamily(windows.AF_INET)
		if addr.Addr().Is6() {
			family = windows.AF_INET6
		}
		row, err := luid.IPInterface(family)
		for retry := 0; err != nil && retry < 20; retry++ {
			time.Sleep(100 * time.Millisecond)
			row, err = luid.IPInterface(family)
		}
		if err != nil {
			dev.Close()
			return nil, errAdapter
		}
		row.NLMTU = tunnelMTU
		row.DadTransmits = 0
		row.SitePrefixLength = 0
		if row.Set() != nil || luid.AddIPAddress(addr) != nil {
			dev.Close()
			return nil, errAdapter
		}
	}
	return dev, nil
}

// Only create volatile, on-link routes on our new adapter. Wintun removes
// that adapter and its routes when the worker releases the handle.
func addRoutes(dev tun.Device, p plan) error {
	luid := winipcfg.LUID(dev.(*tun.NativeTun).LUID())
	for _, route := range p.routes {
		gateway := netip.IPv4Unspecified()
		if route.Addr().Is6() {
			gateway = netip.IPv6Unspecified()
		}
		if luid.AddRoute(route, gateway, 5) != nil {
			return errRoute
		}
	}
	return nil
}
