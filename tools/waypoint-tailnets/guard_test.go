package main

import (
	"context"
	"errors"
	"net/netip"
	"testing"
	"time"

	"tailscale.com/ipn/ipnstate"
	"tailscale.com/types/key"
	"tailscale.com/types/views"
)

func TestGuardRevocation(t *testing.T) {
	for _, reason := range []string{"offline", "expired", "reassigned", "lost account", "changed account", "unreadable", "nil status", "ambiguous", "stalled parent"} {
		t.Run(reason, func(t *testing.T) {
			routes := views.SliceOf([]netip.Prefix{netip.MustParsePrefix("10.2.1.0/24")})
			router := &ipnstate.PeerStatus{ID: "router", Online: true, TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.1")}, PrimaryRoutes: &routes}
			st := &ipnstate.Status{BackendState: "Running", Self: &ipnstate.PeerStatus{ID: "account"}, CurrentTailnet: &ipnstate.TailnetStatus{StableID: "example"}, Peer: map[key.NodePublic]*ipnstate.PeerStatus{key.NewNode().Public(): router}}
			path, err := resolve(st, "10.2.1.2")
			var id identity
			if err != nil || !id.accept(st) {
				t.Fatal("setup")
			}
			var failure error
			guard := newGuard(path, id, func(context.Context) (*ipnstate.Status, error) { return st, failure })
			closed := make(chan struct{})
			f := forward{path: path, stop: func() { close(closed) }}
			ttl := time.Minute
			if reason == "stalled parent" {
				ttl = 100 * time.Millisecond
			}
			f.supervise(guard, ttl)
			defer f.stop()
			if !guard.check(t.Context()) || !f.renew() {
				t.Fatal("healthy link blocked")
			}
			switch reason {
			case "offline":
				router.Online = false
			case "expired":
				router.Expired = true
			case "reassigned":
				router.ID = "replacement"
			case "lost account":
				st.Self = nil
			case "changed account":
				st.CurrentTailnet.StableID = "different"
			case "unreadable":
				failure = errors.New("local status unavailable")
			case "nil status":
				st = nil
			case "ambiguous":
				st.Peer[key.NewNode().Public()] = &ipnstate.PeerStatus{ID: "other", Online: true, TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.2")}, PrimaryRoutes: &routes}
			}
			if reason != "stalled parent" && guard.check(t.Context()) {
				t.Fatal("changed state accepted")
			}
			select {
			case <-closed:
			case <-time.After(2 * time.Second):
				t.Fatal("cleanup did not run")
			}
			if f.renew() || guard.check(t.Context()) {
				t.Fatal("revoked link resumed")
			}
		})
	}
}
