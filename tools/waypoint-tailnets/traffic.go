package main

import (
	"time"

	"tailscale.com/ipn/ipnstate"
	"tailscale.com/types/key"
)

type counters struct{ rx, tx int64 }
type trafficMeter struct {
	at    time.Time
	peers map[key.NodePublic]counters
}

// Measure at the source. UI repaints may drain several snapshots at once.
// Short command-triggered updates must not consume the sampling interval.
func (m *trafficMeter) sample(st *ipnstate.Status, now time.Time) *[2]float64 {
	if st.BackendState != "Running" {
		*m = trafficMeter{}
		return nil
	}
	elapsed := now.Sub(m.at)
	if m.peers != nil && elapsed < time.Second {
		return nil
	}
	next := make(map[key.NodePublic]counters, len(st.Peer))
	var rx, tx float64
	for id, p := range st.Peer {
		if p == nil || p.RxBytes < 0 || p.TxBytes < 0 {
			continue
		}
		next[id] = counters{p.RxBytes, p.TxBytes}
		if prev, ok := m.peers[id]; ok {
			rx += float64(max(0, p.RxBytes-prev.rx))
			tx += float64(max(0, p.TxBytes-prev.tx))
		}
	}
	first := m.peers == nil
	m.at, m.peers = now, next
	if first {
		return nil
	}
	scale := 8e-6 / elapsed.Seconds()
	return &[2]float64{rx * scale, tx * scale}
}
