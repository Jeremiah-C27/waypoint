// Each process owns exactly one tsnet node. Its parent controls it over pipes.
// Closing stdin stops all forwards and the node, without logging out.
package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/netip"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"

	"tailscale.com/ipn"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
	"tailscale.com/types/logger"
)

type peer struct {
	Addresses                []netip.Addr
	Name, IP, Path, RouterID string
	Online                   bool
	Routes                   []string
}
type status struct {
	State, Login, Network, IP, User string
	Peers                           []peer
	Rates                           *[2]float64
}
type command struct {
	RequestID                             uint64
	WatchID                               uint64
	Op, Target, Service, Subnet, RouterID string
	Port                                  uint16
}

type linkClosed struct {
	Closed      uint16
	Interrupted bool `json:"Interrupted,omitempty"`
}

type openResult struct {
	*forward
	RequestID uint64 `json:"RequestID,omitempty"`
	Error     string `json:"Error,omitempty"`
}

func peerName(p *ipnstate.PeerStatus) string {
	if name := strings.TrimSuffix(p.DNSName, "."); name != "" {
		return name
	}
	return strings.TrimSuffix(p.HostName, ".")
}

func show(st *ipnstate.Status) status {
	s := status{State: st.BackendState, Peers: []peer{}}
	if s.State != "Running" {
		s.Login = st.AuthURL
	}
	if st.CurrentTailnet != nil {
		s.Network = st.CurrentTailnet.Name
	}
	if st.Self != nil {
		s.User = st.User[st.Self.UserID].LoginName
	}
	if len(st.TailscaleIPs) > 0 {
		s.IP = st.TailscaleIPs[0].String()
	}
	for _, p := range st.Peer {
		if p == nil || len(p.TailscaleIPs) == 0 {
			continue
		}
		name := peerName(p)
		row := peer{Addresses: p.TailscaleIPs, RouterID: string(p.ID), Name: name, IP: p.TailscaleIPs[0].String(), Online: p.Online && !p.Expired, Routes: []string{}}
		if row.Online && p.Active {
			switch {
			case p.CurAddr != "":
				row.Path = "Direct"
			case p.PeerRelay != "":
				row.Path = "Peer relay"
			case p.Relay != "":
				row.Path = "DERP · " + p.Relay
			}
		}
		if p.PrimaryRoutes != nil {
			for _, r := range p.PrimaryRoutes.All() {
				if privateRoute(r) {
					row.Routes = append(row.Routes, r.String())
				}
			}
		}
		s.Peers = append(s.Peers, row)
	}
	sort.Slice(s.Peers, func(i, j int) bool {
		a, b := s.Peers[i], s.Peers[j]
		if a.Name == b.Name {
			return a.IP < b.IP
		}
		return a.Name < b.Name
	})
	return s
}

// Bind both the prefix and the exact peer chosen at setup. Even a second
// router advertising an identical range may lead to a different private LAN.
type binding struct {
	addr   netip.Addr
	subnet netip.Prefix
	peer   tailcfg.StableNodeID
}

func (b binding) reviewed(c command) bool {
	if !b.subnet.IsValid() {
		return c.Subnet == "" && c.RouterID == ""
	}
	return b.peer != "" && c.RouterID == string(b.peer) && c.Subnet == b.subnet.String()
}

func privateRoute(r netip.Prefix) bool {
	if !r.IsValid() || r.Masked() != r || !r.Addr().IsPrivate() {
		return false
	}
	if r.Addr().Is4() {
		return subnetLast(r).IsPrivate()
	}
	return r.Bits() >= 7
}

// Never pass names to the operating system resolver.
func resolve(st *ipnstate.Status, target string) (binding, error) {
	target = strings.TrimSuffix(strings.TrimSpace(target), ".")
	addr, _ := netip.ParseAddr(target)
	var found, direct binding
	ambiguous := false
	for _, p := range st.Peer {
		if p == nil || len(p.TailscaleIPs) == 0 {
			continue
		}
		if addr.IsValid() {
			for _, a := range p.TailscaleIPs {
				if addr == a {
					// Two peers may overlap briefly during reassignment. Never
					// let randomized map iteration choose which identity wins.
					if direct.addr.IsValid() {
						return binding{}, errors.New("Multiple devices claim this IP. Wait for routing to settle.")
					}
					direct = binding{addr: a, peer: p.ID}
					break
				}
			}
			if !direct.addr.IsValid() && addr.IsPrivate() && p.PrimaryRoutes != nil {
				for _, r := range p.PrimaryRoutes.All() {
					if r.Bits() > found.subnet.Bits() && r.Contains(addr) && privateRoute(r) {
						found = binding{addr: addr, subnet: r, peer: p.ID}
						ambiguous = false
					} else if r == found.subnet && r.IsValid() && p.ID != found.peer {
						ambiguous = true
					}
				}
			}
			continue
		}
		fqdn := peerName(p)
		short, _, _ := strings.Cut(fqdn, ".")
		if target != "" && (strings.EqualFold(target, fqdn) || strings.EqualFold(target, short)) {
			if found.addr.IsValid() {
				return binding{}, errors.New("Ambiguous name. Choose a device by IP.")
			}
			found = binding{addr: p.TailscaleIPs[0], peer: p.ID}
		}
	}
	if direct.addr.IsValid() {
		return direct, nil
	}
	if ambiguous {
		return binding{}, errors.New("Multiple routers claim this subnet. Wait for routing to settle.")
	}
	if found.addr.IsValid() {
		if r := found.subnet; addr.Is4() && r.IsValid() && r.Bits() < 31 && (addr == r.Addr() || addr == subnetLast(r)) {
			return binding{}, errors.New("Choose a host address on the subnet.")
		}
		return found, nil
	}
	return binding{}, errors.New("Choose a peer or an IP on a private subnet routed by this tailnet.")
}

func (b binding) valid(st *ipnstate.Status) bool {
	if st == nil || st.BackendState != "Running" || !b.addr.IsValid() {
		return false
	}
	other, err := resolve(st, b.addr.String())
	if err != nil || other != b || b.peer == "" {
		return false
	}
	for _, p := range st.Peer {
		if p != nil && p.ID == b.peer {
			return p.Online && !p.Expired
		}
	}
	return false
}

func main() {
	migrate := len(os.Args) == 3 && os.Args[2] == "--migrate"
	if (!migrate && len(os.Args) != 2) || !filepath.IsAbs(os.Args[1]) {
		return
	}
	dir := os.Args[1]
	if len(filepath.Base(dir)) != 32 {
		return
	}
	for _, entry := range os.Environ() {
		k, _, _ := strings.Cut(entry, "=")
		if strings.HasPrefix(strings.ToUpper(k), "TS_") || strings.HasPrefix(strings.ToUpper(k), "TSNET_") {
			os.Unsetenv(k)
		}
	}
	out := json.NewEncoder(os.Stdout)
	fail := func(msg string) { out.Encode(map[string]string{"Error": msg}) }
	key := make([]byte, 32)
	if _, err := io.ReadFull(os.Stdin, key); err != nil {
		clear(key)
		return
	}
	store, err := openState(dir, key)
	clear(key)
	if err != nil {
		fail("Cannot read or protect the saved Tailscale account. Check its keyring and local state.")
		return
	}
	if migrate {
		out.Encode(true)
		return
	}
	node := &tsnet.Server{Store: store, Dir: dir, Hostname: "waypoint-" + filepath.Base(dir)[:10], Logf: logger.Discard, UserLogf: logger.Discard}
	lc, err := node.LocalClient()
	if err != nil {
		fail("Could not start Tailscale. Check the local account folder and network.")
		return
	}
	defer node.Close()
	commands := make(chan command)
	go func() {
		defer close(commands)
		in := bufio.NewScanner(os.Stdin)
		for in.Scan() {
			var c command
			if json.Unmarshal(in.Bytes(), &c) != nil {
				return
			}
			commands <- c
		}
	}()
	ticker := time.NewTicker(2 * time.Second)
	defer ticker.Stop()
	links := map[uint16]*forward{}
	defer closeLinks(links, nil)
	var pinned identity
	// Recheck immediately around slow operations such as Wintun setup,
	// without waiting for the next periodic status snapshot.
	current := func() *ipnstate.Status {
		ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
		defer cancel()
		latest, err := lc.Status(ctx)
		if err != nil || latest.BackendState != "Running" || !pinned.accept(latest) {
			return nil
		}
		return latest
	}
	configured := false
	var generation uint64
	var cancelPing context.CancelFunc
	defer func() {
		if cancelPing != nil {
			cancelPing()
		}
	}()
	var watch binding
	var watchID uint64
	var meter trafficMeter
	mode := tailcfg.PingDisco
	var pending bool
	pings := make(chan sample, 1)
	var inventory <-chan inventoryResult
	var inventoryEpoch, connectionEpoch uint64
	for {
		ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
		st, e := lc.Status(ctx)
		if e == nil && st.BackendState == "Running" && !pinned.accept(st) {
			cancel()
			closeLinks(links, nil)
			fail("The account identity changed or is unavailable. Reconnect this account.")
			return
		}
		if e == nil && st.BackendState == "Running" && !configured {
			_, e = lc.EditPrefs(ctx, &ipn.MaskedPrefs{Prefs: ipn.Prefs{RouteAll: true, ShieldsUp: true}, RouteAllSet: true, ShieldsUpSet: true})
			configured = e == nil
			if e != nil {
				cancel()
				fail("Could not enable isolated subnet access.")
				return
			}
		}
		cancel()
		if e != nil || st.BackendState != "Running" {
			configured = false
			connectionEpoch++
			generation++
			if cancelPing != nil {
				cancelPing()
			}
			closeLinks(links, nil)
			watch = binding{}
		}
		if e != nil {
			st = &ipnstate.Status{BackendState: "Unavailable"}
		}
		for key, f := range links {
			if f.available(st) && f.renew() {
				continue
			}
			f.stop()
			delete(links, key)
			out.Encode(linkClosed{Closed: key, Interrupted: true})
			fail("Closed access to " + f.Target + " because the peer, routing or account status changed.")
		}
		if watch.addr.IsValid() {
			if !watch.valid(st) {
				watch = binding{}
				generation++
				if cancelPing != nil {
					cancelPing()
				}
				out.Encode(map[string]any{"WatchStopped": true, "WatchID": watchID})
				fail("The selected ping route is no longer available.")
			}
		}
		report := show(st)
		report.Rates = meter.sample(st, time.Now())
		if out.Encode(report) != nil {
			return
		}
		if watch.addr.IsValid() && !pending {
			pending = true
			ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
			cancelPing = cancel
			go func(ip netip.Addr, kind tailcfg.PingType, epoch uint64) {
				defer cancel()
				r, e := lc.Ping(ctx, ip, kind)
				s := sample{epoch: epoch, Ping: ip.String(), Ms: -1}
				if e == nil && r != nil && r.Err == "" && (kind != tailcfg.PingICMP || r.NodeIP == ip.String()) {
					s.Ms = r.LatencySeconds * 1000
					switch {
					case kind == tailcfg.PingICMP:
						s.Path = "ICMP"
					case r.PeerRelay != "":
						s.Path = "Peer relay"
					case r.Endpoint != "":
						s.Path = "Direct"
					case r.DERPRegionID != 0:
						s.Path = "DERP · " + r.DERPRegionCode
					}
				}
				pings <- s
			}(watch.addr, mode, generation)
		}
	wait:
		for {
			select {
			case <-ticker.C:
				break wait
			case result := <-inventory:
				inventory = nil
				addr, _ := netip.ParseAddr(result.Router)
				subnet, _ := netip.ParsePrefix(result.Inventory)
				if latest := current(); inventoryEpoch != connectionEpoch || latest == nil || !ownsSubnet(latest, addr, subnet, result.RouterID) {
					result.Hosts = nil
					result.Problem = "The selected route changed. Refresh the inventory."
				}
				out.Encode(result)
			case s := <-pings:
				pending = false
				if generation == s.epoch && watch.addr.String() == s.Ping {
					s.WatchID = watchID
					out.Encode(s)
				}
			case c, ok := <-commands:
				if !ok {
					return
				}
				if c.Op == "close_all" {
					closeLinks(links, func(port uint16) { out.Encode(linkClosed{Closed: port}) })
					continue
				}
				if c.Op == "close" {
					if f := links[c.Port]; f != nil {
						f.stop()
						delete(links, c.Port)
					}
					out.Encode(linkClosed{Closed: c.Port})
					continue
				}
				if c.Op == "unwatch" || c.Op == "watch" || c.Op == "icmp" {
					watchID = c.WatchID
					generation++
					if cancelPing != nil {
						cancelPing()
					}
					watch = binding{}
				}
				if c.Op == "unwatch" {
					watch = binding{}
					continue
				}
				reject := func(message string) {
					if c.Op == "open" {
						out.Encode(openResult{RequestID: c.RequestID, Error: message})
					} else {
						fail(message)
					}
				}
				if st.BackendState != "Running" {
					reject("Wait for this account to connect.")
					continue
				}
				if c.Op == "inventory" {
					router, _ := netip.ParseAddr(c.Target)
					subnet, _ := netip.ParsePrefix(c.Subnet)
					if latest := current(); inventory != nil || latest == nil || !ownsSubnet(latest, router, subnet, c.RouterID) {
						out.Encode(inventoryResult{RequestID: c.RequestID, RouterID: c.RouterID, Inventory: c.Subnet, Router: c.Target, Problem: "Check the selected router and retry."})
						continue
					}
					ch := make(chan inventoryResult, 1)
					inventoryEpoch = connectionEpoch
					inventory = ch
					go func(cmd command) {
						result := fetchInventory(node, router, subnet)
						result.RouterID, result.RequestID = cmd.RouterID, cmd.RequestID
						ch <- result
					}(c)
					continue
				}
				path, e := resolve(st, c.Target)
				if e == nil && !path.reviewed(c) {
					e = errors.New("The selected router or subnet changed. Review the route and retry.")
				}
				if e != nil {
					if c.Op == "watch" || c.Op == "icmp" {
						out.Encode(map[string]any{"WatchStopped": true, "WatchID": watchID})
					}
					reject(e.Error())
					continue
				}
				if c.Op == "icmp" || c.Op == "watch" {
					mode = tailcfg.PingDisco
					if c.Op == "icmp" {
						mode = tailcfg.PingICMP
					}
					watch = path
					break wait
				}
				if c.Op != "open" || len(links) >= 32 {
					reject("Close an unused shortcut first.")
					continue
				}
				if latest := current(); !path.valid(latest) {
					reject("The selected route changed. Review the route and retry.")
					break wait
				}
				addr := path.addr
				guard := newGuard(path, pinned, lc.Status)
				var f *forward
				if c.Service == "Windows" {
					f, e = hostRoute(node, addr, guard.check)
					if e == nil {
						for i := uint16(1); i <= 64; i++ {
							if links[i] == nil {
								f.Local = i
								break
							}
						}
					}
				} else {
					f, e = open(node, addr, c.Service, c.Port, guard.check)
				}
				if e != nil {
					guard.revoke()
					reject(e.Error())
					continue
				}
				f.path = path
				f.supervise(guard, linkTTL)
				if !f.available(current()) {
					f.stop()
					reject("The route changed during setup. Review the route and retry.")
					break wait
				}
				if links[f.Local] != nil {
					f.stop()
					reject("Local port already used by another shortcut. Try again.")
					continue
				}
				links[f.Local] = f
				out.Encode(openResult{forward: f, RequestID: c.RequestID})
			}
		}
	}
}

type sample struct {
	WatchID    uint64
	epoch      uint64
	Ping, Path string
	Ms         float64
}

type identity struct {
	node    tailcfg.StableNodeID
	network tailcfg.StableTailnetID
	user    tailcfg.UserID
}

func (id *identity) accept(st *ipnstate.Status) bool {
	if st == nil || st.Self == nil || st.Self.ID == "" || st.Self.Expired || st.CurrentTailnet == nil {
		return false
	}
	current := identity{st.Self.ID, st.CurrentTailnet.StableID, st.Self.UserID}
	if id.node == "" {
		*id = current
	}
	return *id == current
}

func (f *forward) available(st *ipnstate.Status) bool {
	select {
	case <-f.done:
		return false
	default:
	}
	return f.path.valid(st) && (f.healthy == nil || f.healthy())
}

// Tear down every listener and host route before waiting for the UI to
// consume acknowledgements. A slow or suspended parent must not delay cleanup.
func closeLinks(links map[uint16]*forward, notify func(uint16)) {
	for _, f := range links {
		f.stop()
	}
	for port := range links {
		delete(links, port)
		if notify != nil {
			notify(port)
		}
	}
}
