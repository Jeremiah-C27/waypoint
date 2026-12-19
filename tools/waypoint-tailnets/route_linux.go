package main

import (
	"errors"
	"net/netip"
	"tailscale.com/tsnet"
)

func hostRoute(*tsnet.Server, netip.Addr) (*forward, error) {
	return nil, errors.New("Host routes are available on Windows.")
}
