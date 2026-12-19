package main

import (
	"context"
	"sync"
	"time"

	"tailscale.com/ipn/ipnstate"
)

// The normal two-second poll may take up to four seconds. If no verified
// snapshot arrives in that interval plus a second of scheduling slack,
// tear down even when the main loop is blocked on the parent pipe.
const linkTTL = 7 * time.Second

type routeGuard struct {
	path   binding
	pinned identity
	status func(context.Context) (*ipnstate.Status, error)
	ctx    context.Context
	revoke context.CancelFunc
}

func newGuard(path binding, pinned identity, status func(context.Context) (*ipnstate.Status, error)) *routeGuard {
	ctx, cancel := context.WithCancel(context.Background())
	return &routeGuard{path: path, pinned: pinned, status: status, ctx: ctx, revoke: cancel}
}

// Never initiate a new flow using the status cached for display. A failed
// check revokes all flows on this link, even if the next poll succeeds.
func (g *routeGuard) check(parent context.Context) bool {
	if g.ctx.Err() != nil || parent.Err() != nil {
		return false
	}
	ctx, cancel := context.WithTimeout(parent, 2*time.Second)
	defer cancel()
	st, err := g.status(ctx)
	pin := g.pinned
	if err != nil || ctx.Err() != nil || pin.node == "" || !pin.accept(st) || !g.path.valid(st) {
		g.revoke()
		return false
	}
	return g.ctx.Err() == nil
}

func (f *forward) supervise(g *routeGuard, ttl time.Duration) {
	closeLink := sync.OnceFunc(f.stop)
	timer := time.AfterFunc(ttl, g.revoke)
	stop := func() {
		timer.Stop()
		g.revoke()
		closeLink()
	}
	context.AfterFunc(g.ctx, stop)
	f.stop = stop
	f.renew = func() bool {
		if g.ctx.Err() != nil {
			return false
		}
		// A timer whose callback has begun can never be renewed.
		if !timer.Reset(ttl) {
			stop()
			return false
		}
		return g.ctx.Err() == nil
	}
}
