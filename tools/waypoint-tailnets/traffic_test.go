package main

import (
	"testing"
	"time"

	"tailscale.com/ipn/ipnstate"
	"tailscale.com/types/key"
)

func TestTrafficMeterMembershipAndCounterReset(t *testing.T) {
	var meter trafficMeter
	start := time.Unix(100, 0)
	a, b, c := key.NewNode().Public(), key.NewNode().Public(), key.NewNode().Public()
	st := &ipnstate.Status{BackendState: "Running", Peer: map[key.NodePublic]*ipnstate.PeerStatus{a: {RxBytes: 100, TxBytes: 10}, b: {RxBytes: 9_000_000}}}
	if meter.sample(st, start) != nil {
		t.Fatal("first reading has no baseline")
	}
	st.Peer[a].RxBytes += 250_000
	if meter.sample(st, start.Add(200*time.Millisecond)) != nil {
		t.Fatal("extra refresh")
	}
	delete(st.Peer, b)
	st.Peer[c] = &ipnstate.PeerStatus{RxBytes: 3_000_000_000, TxBytes: 100_000_000}
	st.Peer[a].RxBytes += 250_000
	st.Peer[a].TxBytes += 250_000
	if got := meter.sample(st, start.Add(2*time.Second)); got == nil || *got != [2]float64{2, 1} {
		t.Fatalf("membership change %v", got)
	}
	st.Peer[c].RxBytes = 0
	st.Peer[a].RxBytes += 500_000
	if got := meter.sample(st, start.Add(6*time.Second)); got == nil || *got != [2]float64{1, 0} {
		t.Fatalf("reset %v", got)
	}
	st.BackendState = "Unavailable"
	if meter.sample(st, start.Add(7*time.Second)) != nil {
		t.Fatal("offline")
	}
	st.BackendState = "Running"
	if meter.sample(st, start.Add(9*time.Second)) != nil {
		t.Fatal("reconnect reused old baseline")
	}
}
