package main

import (
	"context"
	"errors"
	"net/netip"
	"tailscale.com/tsnet"
)

func hostRoute(*tsnet.Server, netip.Addr, func(context.Context) bool) (*forward, error) {
	return nil, errors.New("Host routes are available on Windows.")
}
