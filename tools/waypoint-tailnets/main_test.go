package main

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http/httptest"
	"net/netip"
	"strings"
	"tailscale.com/ipn"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/net/netns"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
	"tailscale.com/tstest/integration"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/key"
	"tailscale.com/types/logger"
	"tailscale.com/types/views"
	"testing"
	"time"
)

func TestLinkEvents(t *testing.T) {
	f := &forward{Local: 32000, Port: 22, Service: "SSH", Target: "100.64.0.1"}
	for _, tc := range []struct {
		event any
		want  string
	}{
		{linkClosed{Closed: 32000}, `{"Closed":32000}`},
		{linkClosed{Closed: 32000, Interrupted: true}, `{"Closed":32000,"Interrupted":true}`},
		{openResult{RequestID: 1, Error: "Open failed."}, `{"RequestID":1,"Error":"Open failed."}`},
		{openResult{forward: f, RequestID: 2}, `{"Local":32000,"Port":22,"Service":"SSH","Target":"100.64.0.1","RequestID":2}`},
	} {
		data, err := json.Marshal(tc.event)
		if err != nil || string(data) != tc.want {
			t.Fatalf("got %s (%v), want %s", data, err, tc.want)
		}
	}
}

func TestScope(t *testing.T) {
	a := netip.MustParseAddr("100.64.0.1")
	r := views.SliceOf([]netip.Prefix{netip.MustParsePrefix("10.0.0.0/24"), netip.MustParsePrefix("0.0.0.0/0")})
	st := &ipnstate.Status{Peer: map[key.NodePublic]*ipnstate.PeerStatus{key.NewNode().Public(): {DNSName: "server.a.ts.net.", TailscaleIPs: []netip.Addr{a}, PrimaryRoutes: &r}}}
	for _, v := range []string{"server", "Server.A.ts.net", "100.64.0.1", "10.0.0.15"} {
		if _, e := resolve(st, v); e != nil {
			t.Fatal(v, e)
		}
	}
	for _, v := range []string{"localhost", "192.168.1.1", "server.b.ts.net", "100.64.0.2", "8.8.8.8"} {
		if _, e := resolve(st, v); e == nil {
			t.Fatal(v)
		}
	}
	st.Peer = nil
	if _, e := resolve(st, "10.0.0.15"); e == nil {
		t.Fatal("route was withdrawn")
	}
}
func TestConcurrentTailnets(t *testing.T) {
	netns.SetEnabled(false)
	defer netns.SetEnabled(true)
	ctx, cancel := context.WithTimeout(t.Context(), 45*time.Second)
	defer cancel()
	var links []*forward
	var nodes []*tsnet.Server
	for _, label := range []string{"first", "second"} {
		c := &testcontrol.Server{DERPMap: integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1"), DNSConfig: &tailcfg.DNSConfig{Proxied: true}, MagicDNSDomain: "lab.ts.net", Logf: logger.Discard}
		c.HTTPTestServer = httptest.NewServer(c)
		t.Cleanup(c.HTTPTestServer.Close)
		makeNode := func(name string) *tsnet.Server {
			s := &tsnet.Server{ControlURL: c.HTTPTestServer.URL, Dir: t.TempDir(), Hostname: name, Logf: logger.Discard, UserLogf: logger.Discard}
			t.Cleanup(func() { s.Close() })
			if _, e := s.Up(ctx); e != nil {
				t.Fatal(e)
			}
			return s
		}
		server := makeNode("shared")
		ln, e := server.Listen("tcp", ":22")
		if e != nil {
			t.Fatal(e)
		}
		go func() {
			for {
				conn, e := ln.Accept()
				if e != nil {
					return
				}
				io.WriteString(conn, label)
				conn.Close()
			}
		}()
		client := makeNode("waypoint")
		nodes = append(nodes, client)
		lc, _ := client.LocalClient()
		if _, err := lc.EditPrefs(ctx, &ipn.MaskedPrefs{Prefs: ipn.Prefs{RouteAll: true, ShieldsUp: true}, RouteAllSet: true, ShieldsUpSet: true}); err != nil {
			t.Fatal(err)
		}
		target, _ := server.TailscaleIPs()
		for {
			st, e := lc.Status(ctx)
			if e != nil {
				t.Fatal(e)
			}
			var id identity
			if !id.accept(st) {
				t.Fatal("running test account has no usable identity")
			}
			if a, e := resolve(st, target.String()); e == nil && client.Sys().Dialer.Get().UseNetstackForIP(a.addr) {
				break
			}
			time.Sleep(100 * time.Millisecond)
		}
		f, e := open(client, target, "SSH", 22, func(context.Context) bool { return true })
		if e != nil {
			t.Fatal(e)
		}
		t.Cleanup(f.stop)
		links = append(links, f)
		listener, e := server.Listen("udp", ":161")
		if e != nil {
			t.Fatal(e)
		}
		go func() {
			conn, e := listener.Accept()
			if e != nil {
				return
			}
			defer conn.Close()
			b := make([]byte, 128)
			deadline, _ := ctx.Deadline()
			conn.SetDeadline(deadline)
			for {
				n, err := conn.Read(b)
				if err != nil || string(b[:n]) != "request" {
					return
				}
				if _, err := conn.Write([]byte(label)); err != nil {
					return
				}
			}
		}()
		udp, e := open(client, target, "SNMP", 161, func(context.Context) bool { return true })
		if e != nil {
			t.Fatal(e)
		}
		t.Cleanup(udp.stop)
		sock, e := net.Dial("udp4", fmt.Sprintf("127.0.0.1:%d", udp.Local))
		if e != nil {
			t.Fatal(e)
		}
		defer sock.Close()
		b := make([]byte, 128)
		for {
			if ctx.Err() != nil {
				t.Fatal("no UDP reply")
			}
			sock.SetDeadline(time.Now().Add(time.Second))
			sock.Write([]byte("request"))
			if n, e := sock.Read(b); e == nil {
				if string(b[:n]) != label {
					t.Fatal("UDP cross-account response")
				}
				break
			}
		}
		if _, e := open(client, netip.MustParseAddr("127.0.0.1"), "SSH", 22, func(context.Context) bool { return true }); e == nil {
			t.Fatal("unexpected host route")
		}
	}
	if links[0].Target != links[1].Target || links[0].Local == links[1].Local {
		t.Fatal("expected same address, distinct forwards")
	}
	check := func(f *forward, label string) {
		conn, e := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", f.Local), time.Second)
		if e != nil {
			t.Fatal(e)
		}
		defer conn.Close()
		conn.SetDeadline(time.Now().Add(15 * time.Second))
		b, e := io.ReadAll(conn)
		if e != nil || strings.TrimSpace(string(b)) != label {
			t.Fatalf("expected %q got %q (%v)", label, b, e)
		}
	}
	check(links[0], "first")
	check(links[1], "second")
	links[0].stop()
	nodes[0].Close()
	check(links[1], "second")
}

func TestInteractiveLoginAndRestart(t *testing.T) {
	netns.SetEnabled(false)
	defer netns.SetEnabled(true)
	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	c := &testcontrol.Server{RequireAuth: true, DERPMap: integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1"), Logf: logger.Discard}
	c.HTTPTestServer = httptest.NewServer(c)
	t.Cleanup(c.HTTPTestServer.Close)
	dir := t.TempDir()
	start := func() *tsnet.Server {
		store, err := openState(dir, make([]byte, 32))
		if err != nil {
			t.Fatal(err)
		}
		return &tsnet.Server{Store: store, Dir: dir, ControlURL: c.HTTPTestServer.URL, Hostname: "waypoint-test", Logf: logger.Discard, UserLogf: logger.Discard}
	}
	first := start()
	defer first.Close()
	lc, e := first.LocalClient()
	if e != nil {
		t.Fatal(e)
	}
	for {
		state, e := lc.Status(ctx)
		if e != nil {
			t.Fatal(e)
		}
		s := show(state)
		if s.Login != "" {
			if !c.CompleteAuth(s.Login) {
				t.Fatal("could not approve test device")
			}
			break
		}
		time.Sleep(100 * time.Millisecond)
	}
	online, e := first.Up(ctx)
	if e != nil {
		t.Fatal(e)
	}
	if show(online).Login != "" || show(online).IP == "" {
		t.Fatal("expected signed-in state")
	}
	first.Close()
	second := start()
	defer second.Close()
	restored, e := second.Up(ctx)
	if e != nil {
		t.Fatal(e)
	}
	if restored.Self.PublicKey != online.Self.PublicKey {
		t.Fatal("identity changed after restart")
	}
}

func TestPinnedIdentity(t *testing.T) {
	var pin identity
	st := &ipnstate.Status{Self: &ipnstate.PeerStatus{ID: "node"}, CurrentTailnet: &ipnstate.TailnetStatus{StableID: "net"}}
	if !pin.accept(st) || !pin.accept(st) {
		t.Fatal("unchanged account rejected")
	}
	st.CurrentTailnet.StableID = "other"
	if pin.accept(st) {
		t.Fatal("different tailnet accepted")
	}
	st.CurrentTailnet.StableID = "net"
	st.Self.ID = "replacement"
	if pin.accept(st) {
		t.Fatal("different node accepted")
	}
}
func TestShortcutWithdrawal(t *testing.T) {
	routes := views.SliceOf([]netip.Prefix{netip.MustParsePrefix("10.2.0.0/16")})
	peer := &ipnstate.PeerStatus{ID: "router", Online: true, TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.1")}, PrimaryRoutes: &routes}
	st := &ipnstate.Status{Peer: map[key.NodePublic]*ipnstate.PeerStatus{key.NewNode().Public(): peer}}
	for _, service := range []string{"Proxmox", "SNMP", "Windows"} {
		st.BackendState = "Running"
		f := forward{Target: "10.2.1.2", Service: service}
		f.path, _ = resolve(st, f.Target)
		peer.PrimaryRoutes = &routes
		if !f.available(st) {
			t.Fatal(service)
		}
		peer.PrimaryRoutes = nil
		if f.available(st) {
			t.Fatal("withdrawn", service)
		}
		peer.PrimaryRoutes = &routes
		f.healthy = func() bool { return false }
		if f.available(st) {
			t.Fatal("conflicting", service)
		}
	}
}

// Two independent accounts can advertise the same subnet. Exercise interrupted
// setup, failover, withdrawal, repeat repair and replacement without touching a
// system routing table, network or real account.
func TestRouteLifecycle1000Cycles(t *testing.T) {
	ip := netip.MustParseAddr("10.2.1.4")
	makeRoutes := func(cidrs ...string) *views.Slice[netip.Prefix] {
		var values []netip.Prefix
		for _, cidr := range cidrs {
			values = append(values, netip.MustParsePrefix(cidr))
		}
		view := views.SliceOf(values)
		return &view
	}
	original := makeRoutes("10.0.0.0/8", "10.2.1.0/24")
	broad := makeRoutes("10.0.0.0/8")
	narrow := makeRoutes("10.2.1.4/32", "10.2.1.0/24")
	first := &ipnstate.PeerStatus{ID: "first", Online: true, TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.1")}}
	backup := &ipnstate.PeerStatus{ID: "backup", Online: true, TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.2")}}
	st := &ipnstate.Status{
		BackendState:   "Running",
		Self:           &ipnstate.PeerStatus{ID: "self"},
		CurrentTailnet: &ipnstate.TailnetStatus{StableID: "one"},
		Peer:           map[key.NodePublic]*ipnstate.PeerStatus{key.NewNode().Public(): first, key.NewNode().Public(): backup},
	}
	for cycle := 0; cycle < 1000; cycle++ {
		first.PrimaryRoutes = original
		backup.PrimaryRoutes = nil
		var pin identity
		if !pin.accept(st) {
			t.Fatal("pin")
		}
		path, err := resolve(st, ip.String())
		if err != nil || path.subnet.Bits() != 24 {
			t.Fatal("incorrect initial route", cycle)
		}
		stopped, closed := 0, 0
		links := map[uint16]*forward{}
		for index, service := range []string{"Windows", "Proxmox", "SNMP"} {
			ctx, cancel := context.WithCancel(context.Background())
			links[uint16(index+1)] = &forward{path: path, Service: service, Target: ip.String(), done: ctx.Done(), stop: func() { stopped++; cancel() }}
		}
		route := links[1]
		first.PrimaryRoutes = broad
		backup.PrimaryRoutes = original
		if route.available(st) {
			t.Fatal("changed router with identical prefix", cycle)
		}
		backup.PrimaryRoutes = nil
		if route.available(st) {
			t.Fatal("broader fallback", cycle)
		}
		backup.PrimaryRoutes = narrow
		if route.available(st) {
			t.Fatal("more specific replacement", cycle)
		}
		backup.PrimaryRoutes = original
		st.BackendState = "Stopped"
		if route.available(st) || route.available(nil) {
			t.Fatal("interruption", cycle)
		}
		st.BackendState = "Running"
		st.CurrentTailnet.StableID = "two"
		if pin.accept(st) {
			t.Fatal("wrong account", cycle)
		}
		st.CurrentTailnet.StableID = "one"
		notify := func(_ uint16) {
			if stopped != 3 {
				t.Fatal("reported before cleanup", cycle)
			}
			closed++
		}
		closeLinks(links, notify)
		closeLinks(links, notify)
		if len(links) != 0 || route.available(st) || stopped != 3 || closed != 3 {
			t.Fatal("leaked or repeated cleanup", cycle)
		}
	}
}

func TestPeerReplacementAndPrivateRouteBounds(t *testing.T) {
	peer := &ipnstate.PeerStatus{ID: "old", Online: true, TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.1")}}
	st := &ipnstate.Status{BackendState: "Running", Peer: map[key.NodePublic]*ipnstate.PeerStatus{key.NewNode().Public(): peer}}
	path, err := resolve(st, "100.64.0.1")
	if err != nil || !path.valid(st) {
		t.Fatal("peer rejected")
	}
	peer.ID = "new"
	if path.valid(st) {
		t.Fatal("different device acquired old peer IP")
	}
	for _, cidr := range []string{"10.0.0.0/7", "192.168.0.0/15", "172.16.0.0/11", "0.0.0.0/0", "10.1.2.3/16"} {
		if privateRoute(netip.MustParsePrefix(cidr)) {
			t.Fatal("invalid route", cidr)
		}
	}
}

func TestPeerAddressReassignmentOverlap(t *testing.T) {
	addr := netip.MustParseAddr("100.64.0.7")
	oldKey, newKey := key.NewNode().Public(), key.NewNode().Public()
	st := &ipnstate.Status{BackendState: "Running", Peer: map[key.NodePublic]*ipnstate.PeerStatus{
		oldKey: {ID: "old", Online: true, TailscaleIPs: []netip.Addr{addr}},
	}}
	path, err := resolve(st, addr.String())
	if err != nil || !path.valid(st) {
		t.Fatal("initial peer missing")
	}
	st.Peer[newKey] = &ipnstate.PeerStatus{ID: "new", Online: true, TailscaleIPs: []netip.Addr{addr}}
	if _, err = resolve(st, addr.String()); err == nil || path.valid(st) {
		t.Fatal("accepted overlapping direct peer addresses")
	}
	delete(st.Peer, oldKey)
	next, err := resolve(st, addr.String())
	if err != nil || !next.valid(st) || path.valid(st) {
		t.Fatal("replacement did not invalidate old binding")
	}
}

func TestReviewedRouterMustStillOwnPrefix(t *testing.T) {
	b := binding{addr: netip.MustParseAddr("10.7.0.4"), subnet: netip.MustParsePrefix("10.7.0.0/16"), peer: "router-b"}
	if b.reviewed(command{Subnet: "10.7.0.0/16", RouterID: "router-a"}) || b.reviewed(command{Subnet: "10.0.0.0/8", RouterID: "router-b"}) || b.reviewed(command{}) {
		t.Fatal("stale route accepted")
	}
	if !b.reviewed(command{Subnet: "10.7.0.0/16", RouterID: "router-b"}) {
		t.Fatal("matching binding rejected")
	}
	direct := binding{addr: netip.MustParseAddr("100.64.0.1"), peer: "peer"}
	if !direct.reviewed(command{}) || direct.reviewed(command{Subnet: "10.7.0.0/16", RouterID: "router-b"}) {
		t.Fatal("peer and subnet confused")
	}
}

func TestPeerAvailabilityTracksExpiryAndRecovery(t *testing.T) {
	p := &ipnstate.PeerStatus{ID: "router", Online: true, Expired: true, TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.2")}, Active: true, CurAddr: "192.168.1.1:1234"}
	st := &ipnstate.Status{BackendState: "Running", Peer: map[key.NodePublic]*ipnstate.PeerStatus{key.NewNode().Public(): p, key.NewNode().Public(): nil}}
	for _, flags := range [][2]bool{{true, true}, {false, false}, {true, false}} {
		p.Online, p.Expired = flags[0], flags[1]
		rows := show(st).Peers
		want := p.Online && !p.Expired
		if len(rows) != 1 || rows[0].Online != want || (rows[0].Path == "Direct") != want {
			t.Fatalf("flags %v yielded %v", flags, rows)
		}
	}
}

func TestDisplayedFallbackNameAlsoResolves(t *testing.T) {
	addr := netip.MustParseAddr("100.64.0.20")
	peer := &ipnstate.PeerStatus{ID: "device", HostName: "Node.Lab.", Online: true, TailscaleIPs: []netip.Addr{addr, netip.MustParseAddr("fd00::2")}}
	st := &ipnstate.Status{BackendState: "Running", Peer: map[key.NodePublic]*ipnstate.PeerStatus{key.NewNode().Public(): peer}}
	row := show(st).Peers[0]
	if row.Name != "Node.Lab" || len(row.Addresses) != 2 {
		t.Fatal(row)
	}
	for _, name := range []string{row.Name, "node", "NODE.lab."} {
		b, err := resolve(st, name)
		if err != nil || b.addr != addr || !b.valid(st) {
			t.Fatalf("could not use %q: %v", name, err)
		}
	}
	st.Peer[key.NewNode().Public()] = &ipnstate.PeerStatus{ID: "other", DNSName: "node.other.", TailscaleIPs: []netip.Addr{addr.Next()}}
	if _, err := resolve(st, "node"); err == nil {
		t.Fatal("ambiguous fallback name")
	}
}

func TestInventoryOwnershipRequiresSameAvailableRouter(t *testing.T) {
	addr := netip.MustParseAddr("100.64.0.20")
	prefix := netip.MustParsePrefix("10.17.0.0/24")
	routes := views.SliceOf([]netip.Prefix{prefix})
	peer := &ipnstate.PeerStatus{ID: "router", Online: true, TailscaleIPs: []netip.Addr{addr}, PrimaryRoutes: &routes}
	st := &ipnstate.Status{Peer: map[key.NodePublic]*ipnstate.PeerStatus{key.NewNode().Public(): peer, key.NewNode().Public(): nil}}
	valid := func() bool { return ownsSubnet(st, addr, prefix, "router") }
	if !valid() {
		t.Fatal("available router rejected")
	}
	peer.ID = "reassigned"
	if valid() {
		t.Fatal("reassigned router")
	}
	peer.ID = "router"
	peer.Online = false
	if valid() {
		t.Fatal("offline router")
	}
	peer.Online = true
	peer.Expired = true
	if valid() {
		t.Fatal("expired router")
	}
	peer.Expired = false
	st.Peer[key.NewNode().Public()] = &ipnstate.PeerStatus{ID: "duplicate", Online: true, TailscaleIPs: []netip.Addr{addr.Next()}, PrimaryRoutes: &routes}
	if valid() {
		t.Fatal("contested prefix")
	}
}
