package main

import (
	"bufio"
	"io"
	"net"
	"net/netip"
	"slices"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/types/key"
	"tailscale.com/types/views"
	"testing"
)

func TestInventoryScope(t *testing.T) {
	r := netip.MustParseAddr("100.64.0.10")
	subnet := netip.MustParsePrefix("10.12.0.0/24")
	routes := views.SliceOf([]netip.Prefix{subnet})
	st := &ipnstate.Status{Peer: map[key.NodePublic]*ipnstate.PeerStatus{key.NewNode().Public(): {ID: "a", Online: true, TailscaleIPs: []netip.Addr{r}, PrimaryRoutes: &routes}}}
	if !ownsSubnet(st, r, subnet, "a") || ownsSubnet(st, r.Next(), subnet, "a") || ownsSubnet(st, r, netip.MustParsePrefix("10.0.0.0/8"), "a") {
		t.Fatal("incorrect router match")
	}
	raw := []byte(`[{"dst":"10.12.0.5","dev":"br0","lladdr":"00:11:22:33:44:55","state":["REACHABLE"]},{"dst":"10.12.0.6","dev":"br0","lladdr":"00:11:22:33:44:56","state":["FAILED"]},{"dst":"10.12.0.7","dev":"br1","lladdr":"00:11:22:33:44:57","state":["STALE"]},{"dst":"10.12.1.8","dev":"br0","lladdr":"00:11:22:33:44:58","state":["STALE"]}]`)
	got, err := neighbors(raw, subnet, "br0")
	if err != nil || !slices.Equal(got, []netip.Addr{netip.MustParseAddr("10.12.0.5")}) {
		t.Fatal(got, err)
	}
}
func TestInventoryTransport(t *testing.T) {
	for _, test := range []struct {
		body string
		ok   bool
	}{{`["10.1.0.2"]`, true}, {`["10.2.0.2"]`, false}, {`[]`, true}, {`null`, false}, {`garbage`, false}} {
		a, b := net.Pipe()
		go func() {
			defer b.Close()
			s, _ := bufio.NewReader(b).ReadString('\n')
			if s == "10.1.0.0/24\n" {
				io.WriteString(b, test.body)
			}
		}()
		if _, ok := readInventory(a, netip.MustParsePrefix("10.1.0.0/24")); ok != test.ok {
			t.Fatal(test.body)
		}
	}
}
