package main

import (
	"bufio"
	"context"
	"crypto/ecdh"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"net"
	"net/netip"
	"os"
	"slices"
	"time"

	"github.com/pion/stun/v3"
	"golang.zx2c4.com/wireguard/device"
)

const tunnelMTU = 1320

type adapterCommand struct {
	Op      string       `json:"op"`
	Servers []iceServer  `json:"servers,omitempty"`
	Routes  []string     `json:"routes,omitempty"`
	Remote  *negotiation `json:"remote,omitempty"`
}

type linkInfo struct {
	Adapter string `json:"adapter"`
	Client  string `json:"client"`
	counters
}

type adapterReply struct {
	WireGuard *handshakeReport `json:"wireguard,omitempty"`
	State     string           `json:"state"`
	Error     string           `json:"error,omitempty"`
	Peer      *offer           `json:"peer,omitempty"`
	Link      *linkInfo        `json:"link,omitempty"`
}

// Closing Waypoint's input cancels even a pending negotiation. No adapter
// survives a lost supervisor and no JSON is written to the filesystem.
func messages[T any](ctx context.Context, cancel context.CancelFunc, in *os.File, limit int) <-chan T {
	ch := make(chan T)
	go func() {
		defer close(ch)
		defer cancel()
		scan := bufio.NewScanner(in)
		scan.Buffer(make([]byte, 4096), limit)
		for scan.Scan() {
			var cmd T
			err := json.Unmarshal(scan.Bytes(), &cmd)
			clear(scan.Bytes())
			if err != nil {
				return
			}
			select {
			case ch <- cmd:
			case <-ctx.Done():
				return
			}
		}
	}()
	return ch
}

func localState() ([]netip.Prefix, error) {
	addrs, err := localNetworks()
	if err != nil {
		return nil, err
	}
	routes, err := existingRoutes()
	if err != nil {
		return nil, err
	}
	return append(addrs, routes...), nil
}

type routeRecord struct {
	prefix netip.Prefix
	owned  bool
}

func existingRoutes() ([]netip.Prefix, error) {
	records, err := routesFor(nil)
	if err != nil {
		return nil, err
	}
	routes := make([]netip.Prefix, 0, len(records))
	for _, r := range records {
		routes = append(routes, r.prefix)
	}
	return routes, nil
}

// A competing route may be broader (a new LAN) or narrower (another VPN).
// Ignore auxiliary host routes created on our own transient interface.
func checkOwnership(want []netip.Prefix, records []routeRecord, err error) error {
	if err != nil {
		return err
	}
	for _, dst := range want {
		if !dst.Addr().IsPrivate() {
			continue
		}
		found := false
		for _, r := range records {
			if r.owned {
				if r.prefix == dst {
					found = true
				}
			} else if dst.Overlaps(r.prefix) {
				return errConflict
			}
		}
		if !found {
			return errRoute
		}
	}
	return nil
}

type running struct {
	verify func() error
	dev    *device.Device
	name   string
	ip     string
	echo   *net.UDPConn
	hash   string
	seq    uint64
}

func (r *running) close() {
	if r.echo != nil {
		r.echo.Close()
	}
	r.dev.Close()
}

func (r *running) info() *linkInfo {
	return &linkInfo{Adapter: r.name, Client: r.ip, counters: measure(r.dev)}
}

func (r *running) keepAlive() error {
	if r.echo == nil {
		return nil
	}
	r.seq++
	body, _ := json.Marshal(struct {
		Hash    string `json:"session_secret_hash"`
		ID      uint64 `json:"req_id,string"`
		Timeout int    `json:"timeout"`
	}{r.hash, r.seq, 3000})
	r.echo.SetWriteDeadline(time.Now().Add(time.Second))
	if _, err := r.echo.Write(body); err != nil {
		return errDropped
	}
	return nil
}

func establish(ctx context.Context, bind *udpBind, key *ecdh.PrivateKey, p plan, secret string) (*running, error) {
	name := "wp-tp-" + uuid()[:8]
	if _, err := net.InterfaceByName(name); err == nil {
		return nil, errBusy
	}
	handoff := bind.duringSetup()
	adapter, err := createAdapter(name, p)
	handoff()
	if err != nil {
		return nil, err
	}
	dev, err := startWG(adapter, bind, key, p.peerKey, p.routes)
	if err != nil {
		return nil, err
	}
	ready := false
	defer func() {
		if !ready {
			dev.Close()
		}
	}()
	handshake := waitHandshake(ctx, dev)
	bind.trace.Store(nil)
	if !handshake {
		return nil, errHandshake
	}
	// Recheck after the handshake, before adding any LAN routes.
	home, err := localState()
	if err != nil {
		return nil, err
	}
	for _, dest := range p.routes {
		if overlaps(dest, home) {
			return nil, errConflict
		}
	}
	if err := addRoutes(adapter, p); err != nil {
		return nil, err
	}
	r := &running{dev: dev, name: name, ip: p.addresses[0].Addr().String()}
	r.verify = func() error {
		rows, err := routesFor(adapter)
		return checkOwnership(p.routes, rows, err)
	}
	if err := r.verify(); err != nil {
		return nil, err
	}
	if p.echo.IsValid() {
		source := net.UDPAddrFromAddrPort(netip.AddrPortFrom(p.addresses[1].Addr(), 0))
		r.echo, err = net.DialUDP("udp6", source, net.UDPAddrFromAddrPort(p.echo))
		if err != nil {
			return nil, errAdapter
		}
		digest := sha256.Sum256([]byte(secret))
		r.hash = base64.StdEncoding.EncodeToString(digest[:])
		if r.keepAlive() != nil {
			r.echo.Close()
			return nil, errDropped
		}
	}
	ready = true
	return r, nil
}

func nextCommand(ctx context.Context, in <-chan adapterCommand, op string) (adapterCommand, error) {
	select {
	case cmd, ok := <-in:
		if ok && cmd.Op == op {
			return cmd, nil
		}
	case <-ctx.Done():
	case <-time.After(80 * time.Second):
	}
	return adapterCommand{}, errInvalid
}

func adapterSession(ctx context.Context, in <-chan adapterCommand, out *json.Encoder, report *handshakeReport) error {
	if out.Encode(adapterReply{State: "ready"}) != nil {
		return errApproval
	}
	prepare, err := nextCommand(ctx, in, "prepare")
	if err != nil {
		return err
	}
	if len(prepare.Servers) > 40 {
		return errInvalid
	}
	home, err := localState()
	if err != nil {
		return err
	}
	routes, err := checkRoutes(prepare.Routes, home)
	if err != nil {
		return err
	}
	sock, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4zero})
	if err != nil {
		return errNat
	}
	defer sock.Close()
	local, key, err := prepareOffer(ctx, sock, prepare.Servers)
	if err != nil {
		return err
	}
	if out.Encode(adapterReply{State: "offer", Peer: &local}) != nil {
		return errInvalid
	}
	connect, err := nextCommand(ctx, in, "connect")
	if err != nil || connect.Remote == nil {
		return errInvalid
	}
	restoreScheduling := setupScheduling()
	defer func() {
		if restoreScheduling != nil {
			restoreScheduling()
		}
	}()
	path, err := nominate(ctx, sock, endpoints(connect.Remote.Server.Peers.Candidates), local.Secret)
	if err != nil {
		return err
	}
	p, err := tunnelPlan(*connect.Remote, path.endpoint, routes, home)
	if err != nil {
		return err
	}
	trace := &handshakeTrace{integrity: stun.NewShortTermIntegrity(local.Secret)}
	bind := &udpBind{socket: sock, peer: path.endpoint}
	bind.trace.Store(trace)
	live, err := establish(ctx, bind, key, p, local.Secret)
	restoreScheduling()
	restoreScheduling = nil
	if err == errHandshake {
		*report = trace.report()
		if !path.reciprocal {
			return errHandshakeReplyOnly
		}
		if path.changedEndpoint {
			return errHandshakeChanged
		}
	}
	if err != nil {
		return err
	}
	defer live.close()
	status := func() error { return out.Encode(adapterReply{State: "connected", Link: live.info()}) }
	if status() != nil {
		return errInvalid
	}
	tick := time.NewTicker(1500 * time.Millisecond)
	defer tick.Stop()
	for {
		select {
		case <-ctx.Done():
			return nil
		case <-live.dev.Wait():
			return errDropped
		case <-tick.C:
			if err := live.verify(); err != nil {
				return err
			}
			if live.keepAlive() != nil {
				return errDropped
			}
			stats := measure(live.dev)
			if stats.Handshake == 0 || time.Since(time.Unix(stats.Handshake, 0)) > 225*time.Second {
				return errDropped
			}
		case cmd, ok := <-in:
			if !ok || cmd.Op == "disconnect" {
				return nil
			}
			if cmd.Op != "status" || status() != nil {
				return errInvalid
			}
		}
	}
}

func runAdapter(input, output *os.File) int {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	out := json.NewEncoder(output)
	var report handshakeReport
	err := adapterSession(ctx, messages[adapterCommand](ctx, cancel, input, 1<<20), out, &report)
	if err != nil {
		// No library or OS text ever leaves the worker.
		if !slices.Contains([]error{errInvalid, errBusy, errProtocol, errApproval, errDriver, errRoute, errConflict, errNat, errHandshake, errHandshakeReplyOnly, errHandshakeChanged, errAdapter, errDropped}, err) {
			err = errAdapter
		}
		result := adapterReply{State: "error", Error: err.Error()}
		if handshakeTimeout(err) {
			result.WireGuard = &report
		}
		out.Encode(result)
		return 1
	}
	out.Encode(adapterReply{State: "closed"})
	return 0
}
