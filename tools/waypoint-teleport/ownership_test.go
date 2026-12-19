package main

import (
	"net/netip"
	"testing"
)

func TestLiveRouteOwnership(t *testing.T) {
	p := netip.MustParsePrefix
	want := []netip.Prefix{p("10.42.0.0/16"), p("192.168.8.0/24")}
	good := []routeRecord{{want[0], true}, {want[1], true}, {p("192.168.8.255/32"), true}, {p("10.43.0.0/16"), false}}
	if err := checkOwnership(want, good, nil); err != nil {
		t.Fatal(err)
	}
	for _, prefix := range []string{"10.42.0.0/16", "10.0.0.0/8", "10.42.5.0/24", "192.168.8.2/32"} {
		if err := checkOwnership(want, append(good, routeRecord{p(prefix), false}), nil); err != errConflict {
			t.Fatal(prefix, err)
		}
	}
	if checkOwnership(want, good[1:], nil) != errRoute || checkOwnership(want, good, errAdapter) != errAdapter {
		t.Fatal("failed open")
	}
}
