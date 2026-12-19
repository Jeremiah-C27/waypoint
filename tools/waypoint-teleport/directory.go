package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"net"
	"net/netip"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"unicode"
)

// Identifiers are single MQTT topic components and single URL segments.
func identifier(s string) bool {
	if len(s) == 0 || len(s) > 256 || s == "." || s == ".." {
		return false
	}
	for _, r := range s {
		if (r < 'a' || r > 'z') && (r < 'A' || r > 'Z') && (r < '0' || r > '9') && !strings.ContainsRune(":-_.", r) {
			return false
		}
	}
	return true
}

const maxSites = 4096

type site struct {
	ID        string   `json:"id"`
	Host      string   `json:"host"`
	Reference string   `json:"reference"`
	Name      string   `json:"name"`
	Source    string   `json:"source,omitempty"`
	Online    bool     `json:"online"`
	Routes    []string `json:"routes"`
	Conflicts []string `json:"conflicts"`
	// On a VPN record a missing network list is distinct from a list
	// with no permitted LANs. Only the former can use a verified source.
	MissingNetworks bool `json:"missing_networks,omitempty"`
	CanLoadLANs     bool `json:"can_load_lans,omitempty"`
	CanMatch        bool `json:"can_match,omitempty"`
	// Browser navigation only. Never change a gateway ID or API endpoint.
	NetworkServer   bool `json:"network_server,omitempty"`
	AccountNetworks bool `json:"account_networks,omitempty"`
	// Database IDs are not Network URL references. Retain for correlation only.
	gatewayModel             string
	databaseID               string
	vpnRecord, hostConnected bool
	implicitDefault          bool
	resolvedFromAccount      bool
	networkCounts            lanCounts
	lans                     []inventoryLAN
	consoleOnly              bool
	sharedServer             bool
	slot                     int
}

func (s site) imported() bool {
	return s.Source == "manager" || s.Source == "link" || s.Source == "account"
}

// The VPN directory is authoritative whenever it provides a network
// list. A Site Manager lookup is safe only for the same explicit target.
// Never infer it from a name, a shared subnet or a console placeholder.
func (s site) acceptsLANsFrom(m site) bool {
	return s.vpnRecord && s.Online && s.Source == "" && s.MissingNetworks &&
		m.Source == "manager" && m.CanLoadLANs && !m.consoleOnly && reference(m.Reference) &&
		s.Host == m.Host && s.Reference == m.Reference &&
		(s.databaseID == "" || (!s.implicitDefault && m.databaseID == "") || s.databaseID == m.databaseID)
}

// Match two independently scoped records. A host-only VPN placeholder
// needs an exact database ID before it can inherit any account routes.
func (s site) acceptsAccountLANs(m site) bool {
	return s.vpnRecord && s.Online && s.Source == "" && s.MissingNetworks &&
		!s.CanLoadLANs && !s.AccountNetworks && len(s.Routes) == 0 &&
		m.Source == "account" && !m.consoleOnly && m.AccountNetworks && len(m.Routes) > 0 &&
		s.Host == m.Host && reference(m.Reference) && s.Reference == m.Reference &&
		s.databaseID == m.databaseID && (!s.implicitDefault || identifier(s.databaseID))
}

func reference(s string) bool {
	return len(s) > 0 && len(s) <= 64 && identifier(s) && !strings.ContainsAny(s, ":.")
}

func targetID(host, ref string) string {
	if ref == "default" {
		return host
	}
	sum := sha256.Sum256([]byte(host + "\x00" + ref))
	return "network-" + hex.EncodeToString(sum[:])
}

func newSite(host, ref, name string) site {
	name = strings.TrimSpace(name)
	if name == "" || len(name) > 512 || strings.IndexFunc(name, unicode.IsControl) >= 0 {
		name = host
	}
	return site{ID: targetID(host, ref), Host: host, Reference: ref, Name: name, Routes: []string{}, Conflicts: []string{}}
}

type meta struct{ Name, Desc string }
type networkSite struct {
	SiteID, SiteName, Name, InternalReference string
	Meta                                      meta
	Networks                                  []advertisedNetwork
}

type advertisedNetwork struct {
	Name                          optionalText
	IPSubnet                      optionalText `json:"ip_subnet"`
	VLAN, VLANID                  json.RawMessage
	NetworkName, Subnet, RouterIP string
	RoutingAllowed                *bool
}

// Counts describe decoded entries before deduplication, never addresses.
type lanCounts struct {
	Eligible int `json:"eligible"`
	Unscoped int `json:"unscoped"`
	NoFlag   int `json:"no_flag"`
	Denied   int `json:"denied"`
	Excluded int `json:"excluded"`
}

func (c *lanCounts) add(other lanCounts) {
	c.Eligible += other.Eligible
	c.Unscoped += other.Unscoped
	c.NoFlag += other.NoFlag
	c.Denied += other.Denied
	c.Excluded += other.Excluded
}

func (row *site) addNetworks(networks []advertisedNetwork, home []netip.Prefix) error {
	row.inventoryNetworks(networks)
	for _, network := range networks {
		if network.RoutingAllowed == nil {
			row.networkCounts.NoFlag++
			continue
		}
		if !*network.RoutingAllowed {
			row.networkCounts.Denied++
			continue
		}
		subnet, err := netip.ParsePrefix(network.Subnet)
		router, routerErr := netip.ParseAddr(network.RouterIP)
		if err != nil || routerErr != nil || strings.EqualFold(strings.TrimSpace(network.NetworkName), "teleport") ||
			!subnet.Contains(router) || !lan(subnet) {
			row.networkCounts.Excluded++
			continue
		}
		row.networkCounts.Eligible++
		if err := row.addRoute(subnet, home); err != nil {
			return err
		}
	}
	slices.Sort(row.Routes)
	return nil
}

type hostRecord struct {
	ID, HostID, ConnectionID, HostName, ConnectionState string
	Sites                                               []networkSite
}

func localNetworks() ([]netip.Prefix, error) {
	entries, err := net.InterfaceAddrs()
	if err != nil {
		return nil, errRoute
	}
	var list []netip.Prefix
	for _, addr := range entries {
		if n, err := netip.ParsePrefix(addr.String()); err == nil && n.Bits() > 0 {
			list = append(list, n.Masked())
		}
	}
	return list, nil
}

var lans = []netip.Prefix{
	netip.MustParsePrefix("10.0.0.0/8"),
	netip.MustParsePrefix("172.16.0.0/12"),
	netip.MustParsePrefix("192.168.0.0/16"),
}

func lan(p netip.Prefix) bool {
	for _, block := range lans {
		if block.Contains(p.Addr()) && p.Bits() >= block.Bits() {
			return true
		}
	}
	return false
}

func overlaps(n netip.Prefix, others []netip.Prefix) bool {
	return slices.ContainsFunc(others, n.Overlaps)
}

func (row *site) addRoute(subnet netip.Prefix, home []netip.Prefix) error {
	cidr := subnet.Masked().String()
	if slices.Contains(row.Routes, cidr) {
		return nil
	}
	if len(row.Routes) >= 512 {
		return errDirectory
	}
	row.Routes = append(row.Routes, cidr)
	if overlaps(subnet, home) {
		row.Conflicts = append(row.Conflicts, cidr)
	}
	return nil
}

func parseSites(data []byte, home []netip.Prefix) ([]site, error) {
	var response struct{ Data []hostRecord }
	if json.Unmarshal(data, &response) != nil || response.Data == nil || len(response.Data) > maxSites {
		return nil, errDirectory
	}
	rows := make([]site, 0, len(response.Data))
	for _, h := range response.Data {
		host := h.HostID
		if host == "" {
			host = first(h.ConnectionID, h.ID)
		}
		if host == "" {
			continue
		}
		if !identifier(host) {
			return nil, errDirectory
		}
		if len(h.Sites) == 0 {
			h.Sites = []networkSite{{}}
		}
		if len(rows)+len(h.Sites) > maxSites {
			return nil, errDirectory
		}
		for i, n := range h.Sites {
			ref := n.InternalReference
			if ref == "" {
				ref = n.Meta.Name
			}
			// The original single-site directory omits the site reference.
			// Never direct a sibling's request to default by position.
			implicit := ref == "" && len(h.Sites) == 1
			if ref == "" && (implicit || n.Name == "default" || n.SiteName == "default" || n.SiteID == "default") {
				ref = "default"
			}
			label := h.HostName
			if len(h.Sites) > 1 || ref != "default" {
				for _, name := range []string{n.Meta.Desc, n.SiteName, n.Name, ref} {
					if name != "" && name != label {
						if label == "" {
							label = name
						} else {
							label = strings.TrimSpace(label + " · " + name)
						}
						break
					}
				}
			}
			row := newSite(host, ref, label)
			row.vpnRecord, row.databaseID = true, n.SiteID
			row.implicitDefault = implicit
			row.MissingNetworks = len(n.Networks) == 0
			row.hostConnected = strings.EqualFold(h.ConnectionState, "CONNECTED")
			if !reference(ref) {
				row.Reference = ""
				row.Source = "unresolved"
				row.ID = targetID(host, "unresolved:"+strconv.Itoa(i)+":"+n.SiteID)
			} else {
				row.Online = strings.EqualFold(h.ConnectionState, "CONNECTED")
			}
			if err := row.addNetworks(n.Networks, home); err != nil {
				return nil, err
			}
			rows = append(rows, row)
		}
	}
	return rows, nil
}

// The cloud host directory also wraps hosts and pagination in data.
// Reject conflicting cursors instead of silently publishing a partial list.
func pageToken(body []byte) (string, error) {
	raw := bytes.TrimSpace(body)
	var token string
	for depth := 0; depth < 3 && len(raw) > 0 && raw[0] != '['; depth++ {
		var cursor struct {
			NextToken  string
			Pagination struct{ NextToken string }
			Data       json.RawMessage
		}
		if json.Unmarshal(raw, &cursor) != nil {
			return "", errDirectory
		}
		for _, v := range []string{cursor.NextToken, cursor.Pagination.NextToken} {
			if v == "" {
				continue
			}
			if len(v) > 4096 || (token != "" && v != token) {
				return "", errDirectory
			}
			token = v
		}
		raw = bytes.TrimSpace(cursor.Data)
	}
	return token, nil
}

// Both directories issue opaque continuations. Always rebuild the query
// on the original endpoint. Never follow a URL from the response.
func pages(ctx context.Context, endpoint string, get func(context.Context, string) ([]byte, error), consume func([]byte) error) error {
	seen := map[string]bool{}
	next := endpoint
	remaining := 32 << 20
	for page := 0; page < 64; page++ {
		if ctx.Err() != nil {
			return errService
		}
		body, err := get(ctx, next)
		if err != nil {
			return err
		}
		remaining -= len(body)
		token, tokenErr := pageToken(body)
		if remaining < 0 || tokenErr != nil {
			clear(body)
			return errDirectory
		}
		err = consume(body)
		clear(body)
		if err != nil {
			return err
		}
		if token == "" {
			return nil
		}
		if seen[token] {
			return errDirectory
		}
		seen[token] = true
		u, err := url.Parse(endpoint)
		if err != nil {
			return errDirectory
		}
		query := u.Query()
		query.Set("nextToken", token)
		u.RawQuery = query.Encode()
		next = u.String()
	}
	return errDirectory
}

func combine(rows, added []site) ([]site, error) {
	type key struct{ host, db string }
	references := make(map[key]site)
	// A legacy VPN row may have no site identity at all. Its implicit
	// default cannot establish which Network site on a shared console owns
	// a LAN, even when one of the real sites happens to be called default.
	shared := make(map[string]bool)
	for _, s := range added {
		if !s.consoleOnly && s.Reference != "default" {
			shared[s.Host] = true
		}
		if s.databaseID != "" && s.Reference != "" {
			if other, ok := references[key{s.Host, s.databaseID}]; ok && other.Reference != s.Reference {
				return nil, errDirectory
			}
			references[key{s.Host, s.databaseID}] = s
		}
	}
	result := make([]site, 0, len(rows))
	byID := map[string]int{}
	for i, s := range slices.Concat(rows, added) {
		if i < len(rows) && (s.Source == "unresolved" || s.implicitDefault) && s.databaseID != "" {
			if match, ok := references[key{s.Host, s.databaseID}]; ok {
				s.ID, s.Reference, s.Name = match.ID, match.Reference, match.Name
				if s.vpnRecord {
					s.Source = ""
					s.Online = s.hostConnected
					s.resolvedFromAccount = match.Source == "account"
				} else {
					s = match
				}
			}
		}
		if j, ok := byID[s.ID]; ok {
			prev := result[j]
			if prev.Host != s.Host || prev.Reference != s.Reference ||
				(i < len(rows) && (prev.databaseID != s.databaseID || prev.Name != s.Name || prev.Online != s.Online || prev.MissingNetworks != s.MissingNetworks || prev.NetworkServer != s.NetworkServer || !slices.Equal(prev.Routes, s.Routes))) {
				return nil, errDirectory
			}
			if prev.databaseID == s.databaseID && prev.Source == s.Source {
				for _, n := range s.lans {
					result[j].lans = appendLAN(result[j].lans, n.Name, n.Subnet, n.VLAN)
				}
			}
			if prev.Source == "manager" && s.Source == "manager" && !prev.CanLoadLANs && s.CanLoadLANs && prev.databaseID == s.databaseID {
				result[j] = s
			}
			if prev.Source == "account" && s.Source == "account" && s.AccountNetworks && prev.databaseID == s.databaseID {
				if !prev.AccountNetworks {
					result[j].AccountNetworks = true
					result[j].Routes, result[j].Conflicts = s.Routes, s.Conflicts
				} else if !slices.Equal(prev.Routes, s.Routes) {
					// Conflicting reads cannot identify an eligible network.
					result[j].Routes, result[j].Conflicts = []string{}, []string{}
				}
			}
			ambiguousDefault := prev.implicitDefault && prev.databaseID == "" && shared[prev.Host]
			if i >= len(rows) && !ambiguousDefault && prev.acceptsAccountLANs(s) {
				result[j].AccountNetworks, result[j].resolvedFromAccount = true, true
				result[j].Routes, result[j].Conflicts = s.Routes, s.Conflicts
			}
			if i >= len(rows) && !ambiguousDefault && prev.acceptsLANsFrom(s) {
				result[j].CanLoadLANs = true
				result[j].slot = s.slot
				result[j].Routes, result[j].Conflicts = s.Routes, s.Conflicts
			}
			continue
		}
		if len(result) >= maxSites {
			return nil, errDirectory
		}
		byID[s.ID] = len(result)
		result = append(result, s)
	}
	sortSites(result)
	return result, nil
}

func sortSites(result []site) {
	slices.SortFunc(result, func(a, b site) int {
		if n := strings.Compare(strings.ToLower(a.Name), strings.ToLower(b.Name)); n != 0 {
			return n
		}
		return strings.Compare(a.ID, b.ID)
	})
}

func (a *account) vpnDirectory(ctx context.Context, g grant) ([]site, error) {
	local, err := localNetworks()
	if err != nil {
		return nil, err
	}
	if routes, err := existingRoutes(); err == nil {
		local = append(local, routes...)
	}
	var rows []site
	var devices consoleCatalog
	var full bool
	fetch := func(ctx context.Context, endpoint string) ([]byte, error) {
		code, body, err := send(ctx, a.api, endpoint, nil, &g)
		if err != nil {
			return nil, err
		}
		if code != 200 {
			clear(body)
			if code == 401 || code == 403 {
				return nil, errKey
			}
			return nil, errDirectory
		}
		return body, nil
	}
	err = pages(ctx, hostsURL, fetch, func(data []byte) error {
		page, err := parseSites(data, local)
		if err != nil || len(rows)+len(page) > maxSites {
			return errDirectory
		}
		rows = append(rows, page...)
		if hosts, decodeErr := consoleRows(data); !full && decodeErr == nil {
			for _, h := range hosts {
				if err := devices.collect(h, "account"); err != nil {
					full = true
					break
				}
			}
		}
		return nil
	})
	if err != nil {
		return nil, err
	}
	verified, err := combine(rows, nil)
	if err == nil {
		a.vpnSwitches, a.vpnTruncated = devices.devices, full
	}
	return verified, err
}

func (a *account) directory(ctx context.Context, g grant) ([]site, error) {
	rows, err := a.vpnDirectory(ctx, g)
	if err != nil {
		return nil, err
	}
	result, err := mergeDirectory(rows, a.consoles, a.managed, a.visibleLinks(a.links))
	if err == nil {
		a.automatic = rows
	}
	return result, err
}

// Independently validate selected prefixes before creating an adapter, even
// when a site or one of the PC's networks changed during authorization.
func checkRoutes(routes []string, home []netip.Prefix) ([]netip.Prefix, error) {
	if len(routes) == 0 || len(routes) > 128 {
		return nil, errRoute
	}
	result := make([]netip.Prefix, 0, len(routes))
	for _, cidr := range routes {
		p, err := netip.ParsePrefix(cidr)
		if err != nil || !lan(p) || p.Masked().String() != cidr || overlaps(p, result) {
			return nil, errRoute
		}
		if overlaps(p, home) {
			return nil, errConflict
		}
		result = append(result, p)
	}
	return result, nil
}

func chooseRoutes(s site, chosen []string, home []netip.Prefix) ([]string, error) {
	if !s.Online && !s.imported() {
		return nil, errOffline
	}
	if _, err := checkRoutes(chosen, home); err != nil {
		return nil, err
	}
	if s.imported() && len(s.Routes) == 0 && !s.AccountNetworks {
		return slices.Clone(chosen), nil
	}
	for _, r := range chosen {
		if !slices.Contains(s.Routes, r) {
			return nil, errChanged
		}
	}
	return slices.Clone(chosen), nil
}
