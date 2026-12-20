package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"golang.org/x/sys/unix"
	"io"
	"net"
	"net/netip"
	"os"
	"os/exec"
	"slices"
	"syscall"
	"tailscale.com/client/local"
	"time"
)

// Explicit, foreground export of a local Linux neighbor cache. No probes.
func init() {
	if len(os.Args) < 2 || os.Args[1] != "--share-neighbors" {
		return
	}
	if len(os.Args) != 4 {
		fmt.Fprintln(os.Stderr, "Usage: waypoint-tailnets --share-neighbors CLIENT_IP SUBNET")
		os.Exit(2)
	}
	if err := share(os.Args[2], os.Args[3]); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	os.Exit(0)
}

func neighbors(raw []byte, subnet netip.Prefix, iface string) ([]netip.Addr, error) {
	var entries []struct {
		Dst, Dev, Lladdr string
		State            []string
	}
	if err := json.Unmarshal(raw, &entries); err != nil {
		return nil, err
	}
	ips := []netip.Addr{}
	for _, row := range entries {
		if row.Dev != iface || row.Lladdr == "" || !slices.ContainsFunc(row.State, func(s string) bool {
			return s == "REACHABLE" || s == "STALE" || s == "DELAY" || s == "PROBE" || s == "PERMANENT"
		}) {
			continue
		}
		ip, err := netip.ParseAddr(row.Dst)
		if err == nil && subnet.Contains(ip) && ip.IsPrivate() {
			ips = append(ips, ip)
		}
	}
	slices.SortFunc(ips, netip.Addr.Compare)
	ips = slices.Compact(ips)
	if len(ips) > 2048 {
		return nil, errors.New("More than 2048 entries. Choose a smaller network.")
	}
	return ips, nil
}

func lanInterface(subnet netip.Prefix) (string, error) {
	devices, err := net.Interfaces()
	if err != nil {
		return "", err
	}
	name := ""
	for _, dev := range devices {
		if dev.Flags&net.FlagUp == 0 || dev.Flags&net.FlagBroadcast == 0 {
			continue
		}
		addrs, err := dev.Addrs()
		if err != nil {
			return "", err
		}
		for _, addr := range addrs {
			p, err := netip.ParsePrefix(addr.String())
			if err != nil || !p.Contains(subnet.Addr()) || p.Bits() > subnet.Bits() {
				continue
			}
			if name != "" && name != dev.Name {
				return "", errors.New("Ambiguous local network.")
			}
			name = dev.Name
		}
	}
	if name == "" {
		return "", errors.New("Choose a directly attached IPv4 LAN.")
	}
	return name, nil
}

func share(client, network string) error {
	allowed, e := netip.ParseAddr(client)
	subnet, err := netip.ParsePrefix(network)
	if e != nil || err != nil || !netip.MustParsePrefix("100.64.0.0/10").Contains(allowed) || !subnet.Addr().Is4() || !subnet.Addr().IsPrivate() || subnet.Masked() != subnet || !subnetLast(subnet).IsPrivate() {
		return errors.New("Expected a Tailscale IPv4 client and private IPv4 subnet.")
	}
	iface, err := lanInterface(subnet)
	if err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	lc := new(local.Client)
	st, err := lc.Status(ctx)
	cgnat := netip.MustParsePrefix("100.64.0.0/10")
	var tsIP netip.Addr
	for _, ip := range st.TailscaleIPs {
		if ip.Is4() && cgnat.Contains(ip) {
			tsIP = ip
			break
		}
	}
	if err != nil || st.BackendState != "Running" || !tsIP.IsValid() {
		return errors.New("Start the Tailscale client on this router first.")
	}
	tsIface, err := lanInterface(netip.PrefixFrom(tsIP, 32))
	if err != nil {
		return errors.New("Start the Tailscale client on this router first.")
	}
	peer, err := lc.WhoIs(ctx, allowed.String())
	if err != nil || peer.Node == nil || peer.Node.StableID == "" || !slices.Contains(peer.Node.Addresses, netip.PrefixFrom(allowed, 32)) {
		return errors.New("Waypoint device not visible to this router.")
	}
	cfg := net.ListenConfig{Control: func(_, _ string, raw syscall.RawConn) error {
		var bindErr error
		if err := raw.Control(func(fd uintptr) { bindErr = unix.BindToDevice(int(fd), tsIface.Name) }); err != nil {
			return err
		}
		return bindErr
	}}
	socket, err := cfg.Listen(ctx, "tcp4", netip.AddrPortFrom(tsIP, inventoryPort).String())
	if err != nil {
		return err
	}
	listener := socket.(*net.TCPListener)
	defer listener.Close()
	listener.SetDeadline(time.Now().Add(10 * time.Minute))
	fmt.Printf("Sharing cached %s addresses with %s for ten minutes. Ctrl+C stops sharing.\n", subnet, allowed)
	for {
		conn, err := listener.AcceptTCP()
		if err != nil {
			if errors.Is(err, os.ErrDeadlineExceeded) {
				return nil
			}
			return err
		}
		func() {
			defer conn.Close()
			if conn.RemoteAddr().(*net.TCPAddr).AddrPort().Addr() != allowed {
				return
			}
			conn.SetDeadline(time.Now().Add(3 * time.Second))
			line, err := bufio.NewReader(io.LimitReader(conn, 64)).ReadString('\n')
			if err != nil || line != network+"\n" {
				return
			}
			c, stop := context.WithTimeout(context.Background(), 2*time.Second)
			defer stop()
			current, err := lc.WhoIs(c, conn.RemoteAddr().String())
			if err != nil || current.Node == nil || current.Node.StableID != peer.Node.StableID {
				return
			}
			if name, err := lanInterface(subnet); err != nil || name != iface {
				return
			}
			path := "/usr/sbin/ip"
			if _, err := os.Stat(path); err != nil {
				path = "/sbin/ip"
			}
			cmd := exec.CommandContext(c, path, "-j", "-4", "neigh", "show")
			cmd.Env = []string{"LANG=C", "PATH=/usr/sbin:/usr/bin:/sbin:/bin"}
			raw, err := cmd.Output()
			if err != nil {
				return
			}
			rows, err := neighbors(raw, subnet, iface)
			if err != nil {
				fmt.Fprintln(os.Stderr, err)
				return
			}
			// A Proxmox node may itself be the subnet router and never
			// appears in its own neighbor cache.
			if dev, err := net.InterfaceByName(iface); err == nil {
				addrs, _ := dev.Addrs()
				for _, addr := range addrs {
					if p, e := netip.ParsePrefix(addr.String()); e == nil && subnet.Contains(p.Addr()) && len(rows) < 2048 {
						rows = append(rows, p.Addr())
					}
				}
			}
			json.NewEncoder(conn).Encode(rows)
		}()
	}
}
