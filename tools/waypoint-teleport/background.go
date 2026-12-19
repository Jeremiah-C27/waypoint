package main

import (
	"context"
	"encoding/json"
	"maps"
	"net/netip"
	"slices"
	"strconv"
	"time"
)

// Inventory is display data. In particular, a subnet in a Network response
// does not imply that the gateway has allowed it for Teleport.
type inventoryLAN struct {
	Name   string `json:"name"`
	Subnet string `json:"subnet,omitempty"`
	VLAN   int    `json:"vlan,omitempty"`
}
type siteRead struct {
	ID           string         `json:"id"`
	Host         string         `json:"host"`
	Reference    string         `json:"reference"`
	Networks     []inventoryLAN `json:"networks,omitempty"`
	NetworkState string         `json:"network_state"`
	DeviceState  string         `json:"device_state"`
}
type inventorySnapshot struct {
	next      int
	Subject   string        `json:"subject"`
	Rows      []siteRead    `json:"rows"`
	Switches  []cloudSwitch `json:"switches"`
	Truncated bool          `json:"truncated"`
}

func vlanNumber(raw ...json.RawMessage) int {
	for _, value := range raw {
		var text string
		if json.Unmarshal(value, &text) != nil {
			text = string(value)
		}
		if id, err := strconv.Atoi(text); err == nil && id > 0 && id < 4095 {
			return id
		}
	}
	return 0
}

func appendLAN(rows []inventoryLAN, name, subnet string, vlan int) []inventoryLAN {
	if len(rows) >= 512 {
		return rows
	}
	n := inventoryLAN{Name: labelText(name), VLAN: vlan}
	if p, err := netip.ParsePrefix(subnet); err == nil && lan(p) {
		n.Subnet = p.Masked().String()
	}
	if (n.Subnet == "" && vlan == 0) || slices.Contains(rows, n) {
		return rows
	}
	return append(rows, n)
}

func (s *site) inventoryNetworks(rows []advertisedNetwork) {
	for _, n := range rows {
		s.lans = appendLAN(s.lans, first(n.NetworkName, string(n.Name)), first(n.Subnet, string(n.IPSubnet)), vlanNumber(n.VLANID, n.VLAN))
	}
}

func inventoryStateFor(err error) string {
	switch err {
	case errNotFound:
		return "missing"
	case errSession:
		return "expired"
	case nil:
		return "read"
	default:
		return issue(err)
	}
}

func (c connector) readLANInventory(ctx context.Context) ([]inventoryLAN, error) {
	networks, err := listNetwork[lanDetails](ctx, c, "/networks", "", 512)
	if err != nil {
		return nil, err
	}
	var out []inventoryLAN
	reads := 0
	for _, n := range networks {
		if !n.Enabled {
			continue
		}
		if !reference(n.ID) {
			return nil, errManager
		}
		if (n.gateway() && n.IPv4Configuration.HostIPAddress == "") || n.VLANID == 0 {
			if reads >= 64 {
				return out, errManager
			}
			reads++
			var detail lanDetails
			if err := c.read(ctx, "/networks/"+n.ID, &detail); err != nil {
				return out, err
			}
			if detail.ID != n.ID || !detail.Enabled {
				return nil, errChanged
			}
			if detail.VLANID == 0 {
				detail.VLANID = n.VLANID
			}
			n = detail
		}
		var subnet string
		ip := n.IPv4Configuration
		if addr, err := netip.ParseAddr(ip.HostIPAddress); err == nil && addr.Is4() && ip.PrefixLength >= 8 && ip.PrefixLength <= 32 {
			subnet = netip.PrefixFrom(addr, ip.PrefixLength).String()
		}
		if n.VLANID < 0 || n.VLANID > 4094 {
			n.VLANID = 0
		}
		out = appendLAN(out, n.Name, subnet, n.VLANID)
	}
	return out, nil
}

// Copy only the inventory inputs. Neither the account's mutable slices nor
// its HTTP client (whose jar is reset on logout) may be modified by a job.
func (a *account) inventoryReader() *account {
	b := newAccount(a.api.Transport)
	b.auth.Jar = a.auth.Jar
	b.subject, b.active, b.linksLoaded = a.subject, a.active, true
	b.links = slices.Clone(a.links)
	b.background = true
	b.blocked = maps.Clone(a.blocked)
	b.automatic, b.consoles, b.managed = slices.Clone(a.automatic), slices.Clone(a.consoles), slices.Clone(a.managed)
	b.consoleSwitches, b.vpnSwitches = slices.Clone(a.consoleSwitches), slices.Clone(a.vpnSwitches)
	b.vpnIssue, b.accountIssue, b.remoteReport, b.vpnTruncated = a.vpnIssue, a.accountIssue, a.remoteReport, a.vpnTruncated
	for i, s := range a.scopes {
		if s != nil {
			b.scopes[i] = &managerScope{key: slices.Clone(s.key), sites: slices.Clone(s.sites), devices: slices.Clone(s.devices), summary: s.summary}
		}
	}
	return b
}

func (a *account) snapshot(ctx context.Context, targets []site, fresh bool, offset int) inventorySnapshot {
	defer a.close()
	data := inventorySnapshot{Subject: a.subject, Rows: make([]siteRead, len(targets)), Switches: []cloudSwitch{}}
	all := targets
	var problem error
	if fresh {
		all, problem = a.list(ctx)
	}
	byID := map[string]site{}
	hostSize := map[string]int{}
	sourceSites := map[string][]site{}
	for _, source := range [][]site{a.automatic, a.consoles, a.managed} {
		for _, s := range source {
			if len(s.lans) > 0 {
				sourceSites[s.ID] = append(sourceSites[s.ID], s)
			}
		}
	}
	for _, s := range all {
		byID[s.ID] = s
		hostSize[s.Host]++
	}
	allowed := map[string]bool{}
	hosts := map[string]bool{}
	for i, target := range targets {
		r := siteRead{ID: target.ID, Host: target.Host, Reference: target.Reference, NetworkState: "absent", DeviceState: "absent"}
		match, ok := byID[target.ID]
		switch {
		case a.blocked[target.Host]:
			r.NetworkState = "denied"
		case !ok:
			r.NetworkState = first(a.accountIssue, a.Issue, a.vpnIssue, "missing")
			if problem != nil && problem != errNoSites {
				r.NetworkState = inventoryStateFor(problem)
			}
		case match.Host != target.Host || match.Reference != target.Reference || (match.databaseID != "" && target.databaseID != "" && match.databaseID != target.databaseID):
			r.NetworkState = "missing"
		case target.Reference == "":
			r.NetworkState = "unresolved"
		default:
			hosts[target.Host], allowed[target.ID] = true, true
			for _, s := range sourceSites[target.ID] {
				if s.Host != target.Host || s.Reference != target.Reference || (s.implicitDefault && hostSize[s.Host] > 1) || (s.databaseID != "" && match.databaseID != "" && s.databaseID != match.databaseID) {
					continue
				}
				for _, n := range s.lans {
					r.Networks = appendLAN(r.Networks, n.Name, n.Subnet, n.VLAN)
				}
			}
			if match.Source == "link" {
				r.NetworkState = first(a.accountIssue, a.Issue, "absent")
			}
		}
		r.DeviceState = r.NetworkState
		if len(r.Networks) > 0 {
			r.NetworkState = "read"
		}
		data.Rows[i] = r
	}
	// Recheck capabilities on each pass. Use only the slot that supplied
	// the exact host and site. Rotate the start point for large deployments.
	var extra consoleCatalog
	checked := 0
	limited := false
	for i := range targets {
		idx := (offset + i) % len(targets)
		t, r := targets[idx], &data.Rows[idx]
		if !allowed[t.ID] {
			continue
		}
		for _, scope := range a.scopes {
			if scope == nil || !slices.ContainsFunc(scope.sites, func(s site) bool {
				return s.Host == t.Host && s.Reference == t.Reference && (t.databaseID == "" || s.databaseID == "" || t.databaseID == s.databaseID)
			}) {
				continue
			}
			if scope.summary.DeviceIssue == "limited" || scope.summary.SiteIssue == "limited" {
				limited = true
			}
			if scope.summary.DeviceIssue != "" {
				r.DeviceState = scope.summary.DeviceIssue
			}
			if scope.summary.Network == nil || !*scope.summary.Network {
				if scope.summary.Network != nil && len(r.Networks) == 0 {
					r.NetworkState = "no_grant"
				}
				continue
			}
			if limited || checked >= 64 || ctx.Err() != nil {
				r.NetworkState = "queued"
				if limited {
					r.NetworkState = "limited"
				}
				if r.DeviceState == "absent" {
					r.DeviceState = r.NetworkState
				}
				break
			}
			if checked > 0 && !pause(ctx, 150*time.Millisecond) {
				r.NetworkState = "queued"
				r.DeviceState = "queued"
				continue
			}
			checked++
			data.next = (idx + 1) % len(targets)
			func() {
				perSite, cancel := context.WithTimeout(ctx, 12*time.Second)
				defer cancel()
				c, err := a.connector(perSite, string(scope.key), t)
				if err != nil {
					r.NetworkState = inventoryStateFor(err)
					r.DeviceState = r.NetworkState
					limited = err == errLimit
					return
				}
				nets, err := c.readLANInventory(perSite)
				r.NetworkState = inventoryStateFor(err)
				if err == nil || len(nets) > 0 {
					r.Networks = nets
				}
				if err == errLimit {
					limited = true
					r.DeviceState = "limited"
					return
				}
				devices, err := listNetwork[cloudDevice](perSite, c, "/devices", "", maxSwitches)
				if err == nil {
					for j := range devices {
						devices[j].SiteID, devices[j].InternalReference = "", ""
					}
					err = extra.addDevices(t.Host, t.Name, "", t.Reference, devices)
				}
				r.DeviceState = inventoryStateFor(err)
				limited = err == errLimit
			}()
			break
		}
	}
	a.consoleSwitches = append(extra.devices, a.consoleSwitches...)
	switches, full := a.switches(all)
	data.Truncated = full || a.vpnTruncated
	found := map[string]bool{}
	for _, d := range switches {
		if d.Site != "" && !allowed[d.Site] {
			continue
		}
		if d.Site == "" && !hosts[d.Host] && !slices.ContainsFunc(targets, func(t site) bool { return t.Host == d.Host && t.Reference == "" && !a.blocked[t.Host] }) {
			continue
		}
		data.Switches = append(data.Switches, d)
		found[d.Site] = true
	}
	for i, r := range data.Rows {
		if found[r.ID] && r.DeviceState == "absent" {
			data.Rows[i].DeviceState = "read"
		}
	}
	return data
}

type inventoryLoop struct {
	enabled bool
	cancel  context.CancelFunc
	result  <-chan inventorySnapshot
	timer   <-chan time.Time
	offset  int
}

func (w *inventoryLoop) stop() {
	if w.cancel != nil {
		w.cancel()
	}
	w.cancel, w.result, w.timer = nil, nil, nil
}
func (w *inventoryLoop) begin(ctx context.Context, s *supervisor, fresh bool) {
	w.stop()
	if !w.enabled || !s.account.active || s.account.subject == "" {
		return
	}
	reader, targets := s.account.inventoryReader(), slices.Clone(s.sites)
	ctx, w.cancel = context.WithTimeout(ctx, 2*time.Minute)
	result := make(chan inventorySnapshot, 1)
	w.result = result
	offset := w.offset
	go func() { result <- reader.snapshot(ctx, targets, fresh, offset) }()
}
