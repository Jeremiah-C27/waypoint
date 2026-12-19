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
	Name, IP, Path string
	Online         bool
	Routes         []string
}
type status struct {
	State, Login, Network, IP, User string
	Peers                           []peer
	Rx, Tx                          int64
}
type command struct {
	Op, Target, Service, Subnet string
	Port                        uint16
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
		if len(p.TailscaleIPs) == 0 {
			continue
		}
		name := strings.TrimSuffix(p.DNSName, ".")
		if name == "" {
			name = p.HostName
		}
		row := peer{Name: name, IP: p.TailscaleIPs[0].String(), Online: p.Online, Routes: []string{}}
		if p.Active {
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
				if r.Bits() > 0 && r.Addr().IsPrivate() {
					row.Routes = append(row.Routes, r.String())
				}
			}
		}
		s.Peers = append(s.Peers, row)
		s.Rx += p.RxBytes
		s.Tx += p.TxBytes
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

// Resolve only this node's peers or a private address on a primary route.
// Never pass user names to the operating system resolver.
func resolve(st *ipnstate.Status, target string) (netip.Addr, error) {
	target = strings.TrimSuffix(strings.TrimSpace(target), ".")
	addr, _ := netip.ParseAddr(target)
	var found netip.Addr
	for _, p := range st.Peer {
		if len(p.TailscaleIPs) == 0 {
			continue
		}
		for _, a := range p.TailscaleIPs {
			if addr == a {
				return a, nil
			}
		}
		if addr.IsPrivate() && p.PrimaryRoutes != nil {
			for _, r := range p.PrimaryRoutes.All() {
				if r.Bits() > 0 && r.Addr().IsPrivate() && r.Contains(addr) {
					return addr, nil
				}
			}
		}
		fqdn := strings.TrimSuffix(p.DNSName, ".")
		short, _, _ := strings.Cut(fqdn, ".")
		if !addr.IsValid() && target != "" && (strings.EqualFold(target, fqdn) || strings.EqualFold(target, short)) {
			if found.IsValid() {
				return netip.Addr{}, errors.New("Ambiguous name. Choose a device by IP.")
			}
			found = p.TailscaleIPs[0]
		}
	}
	if found.IsValid() {
		return found, nil
	}
	return found, errors.New("Choose a peer or an IP on a private subnet routed by this tailnet.")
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
	defer func() {
		for _, f := range links {
			f.stop()
		}
	}()
	var pinned identity
	configured := false
	var generation uint64
	var cancelPing context.CancelFunc
	defer func() {
		if cancelPing != nil {
			cancelPing()
		}
	}()
	var watch netip.Addr
	mode := tailcfg.PingDisco
	var pending bool
	pings := make(chan sample, 1)
	var inventory <-chan inventoryResult
	for {
		ctx, cancel := context.WithTimeout(context.Background(), 4*time.Second)
		st, e := lc.Status(ctx)
		if e == nil && st.BackendState == "Running" && !pinned.accept(st) {
			cancel()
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
			generation++
			if cancelPing != nil {
				cancelPing()
			}
			for port, f := range links {
				f.stop()
				delete(links, port)
			}
			watch = netip.Addr{}
		}
		if e != nil {
			st = &ipnstate.Status{BackendState: "Unavailable"}
		}
		for key, f := range links {
			if !f.available(st) {
				f.stop()
				delete(links, key)
				out.Encode(map[string]uint16{"Closed": key})
				fail("Closed access to " + f.Target + " because the route disappeared or conflicts with another connection.")
			}
		}
		if watch.IsValid() {
			if _, err := resolve(st, watch.String()); err != nil {
				watch = netip.Addr{}
				generation++
				if cancelPing != nil {
					cancelPing()
				}
				out.Encode(map[string]bool{"WatchStopped": true})
				fail("The selected ping route is no longer available.")
			}
		}
		if out.Encode(show(st)) != nil {
			return
		}
		if watch.IsValid() && !pending {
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
			}(watch, mode, generation)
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
				if st.BackendState != "Running" || !ownsSubnet(st, addr, subnet) {
					result.Hosts = nil
					result.Problem = "The selected route changed. Refresh the inventory."
				}
				out.Encode(result)
			case s := <-pings:
				pending = false
				if generation == s.epoch && watch.String() == s.Ping {
					out.Encode(s)
				}
			case c, ok := <-commands:
				if !ok {
					return
				}
				if c.Op == "close" {
					if f := links[c.Port]; f != nil {
						f.stop()
						delete(links, c.Port)
					}
					out.Encode(map[string]uint16{"Closed": c.Port})
					continue
				}
				if c.Op == "unwatch" || c.Op == "watch" || c.Op == "icmp" {
					generation++
					if cancelPing != nil {
						cancelPing()
					}
					watch = netip.Addr{}
				}
				if c.Op == "unwatch" {
					watch = netip.Addr{}
					continue
				}
				if st.BackendState != "Running" {
					fail("Wait for this account to connect.")
					continue
				}
				if c.Op == "inventory" {
					router, _ := netip.ParseAddr(c.Target)
					subnet, _ := netip.ParsePrefix(c.Subnet)
					if inventory != nil || !ownsSubnet(st, router, subnet) {
						out.Encode(inventoryResult{Inventory: c.Subnet, Router: c.Target, Problem: "Check the selected router and retry."})
						continue
					}
					ch := make(chan inventoryResult, 1)
					inventory = ch
					go func() { ch <- fetchInventory(node, router, subnet) }()
					continue
				}
				addr, e := resolve(st, c.Target)
				if e != nil {
					if c.Op == "watch" || c.Op == "icmp" {
						out.Encode(map[string]bool{"WatchStopped": true})
					}
					fail(e.Error())
					continue
				}
				if c.Op == "icmp" || c.Op == "watch" {
					mode = tailcfg.PingDisco
					if c.Op == "icmp" {
						mode = tailcfg.PingICMP
					}
					watch = addr
					break wait
				}
				if c.Op != "open" || len(links) >= 32 {
					fail("Close an unused shortcut first.")
					continue
				}
				var f *forward
				if c.Service == "Windows" {
					f, e = hostRoute(node, addr)
					if e == nil {
						for i := uint16(1); i <= 64; i++ {
							if links[i] == nil {
								f.Local = i
								break
							}
						}
					}
				} else {
					f, e = open(node, addr, c.Service, c.Port)
				}
				if e != nil {
					fail(e.Error())
					continue
				}
				if links[f.Local] != nil {
					f.stop()
					fail("Local port already used by another shortcut. Try again.")
					continue
				}
				links[f.Local] = f
				out.Encode(f)
			}
		}
	}
}

type sample struct {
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
	if st.Self == nil || st.Self.ID == "" || st.CurrentTailnet == nil {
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
	_, err := resolve(st, f.Target)
	return err == nil && (f.healthy == nil || f.healthy())
}
