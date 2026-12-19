// Optional, read-only UniFi Network lookups for an explicitly chosen site.
// The Site Manager object ID is not the integration API's local site UUID.
package main

import (
	"context"
	"encoding/json"
	"net/netip"
	"net/url"
	"slices"
	"strconv"
	"strings"
	"time"
)

type connector struct {
	account *account
	key     string
	base    string
}

func (c connector) read(ctx context.Context, path string, out any) error {
	body, err := c.account.managerRead(ctx, c.key, c.base+path)
	if err != nil {
		return err
	}
	defer clear(body)
	if json.Unmarshal(body, out) != nil {
		return errManager
	}
	return nil
}

func listNetwork[T any](ctx context.Context, c connector, path, filter string, limit int) ([]T, error) {
	var rows []T
	for range 32 {
		var page struct {
			Data                      []T
			Count, Offset, TotalCount *int
		}
		query := url.Values{"offset": {strconv.Itoa(len(rows))}, "limit": {strconv.Itoa(min(limit, 100))}}
		if filter != "" {
			query.Set("filter", filter)
		}
		if err := c.read(ctx, path+"?"+query.Encode(), &page); err != nil {
			return nil, err
		}
		if page.Data == nil || page.Offset == nil || *page.Offset != len(rows) ||
			page.Count == nil || *page.Count != len(page.Data) || page.TotalCount == nil ||
			*page.TotalCount > limit || *page.TotalCount < len(rows)+len(page.Data) {
			return nil, errManager
		}
		rows = append(rows, page.Data...)
		if len(rows) == *page.TotalCount {
			return rows, nil
		}
		if len(page.Data) == 0 {
			return nil, errManager
		}
	}
	return nil, errManager
}

type localSite struct{ ID, InternalReference, Name string }

// The upstream application path and older /proxy path have the same
// contract. Use the older route only when the application route is absent.
func (a *account) networkConsole(ctx context.Context, key, host string) (connector, []localSite, error) {
	if !identifier(host) {
		return connector{}, nil, errInvalid
	}
	base := managerURL + "/connector/consoles/" + host
	for _, app := range []string{"/network/integration/v1", "/proxy/network/integration/v1"} {
		c := connector{account: a, key: key, base: base + app}
		sites, err := listNetwork[localSite](ctx, c, "/sites", "", maxSites)
		if err == errNotFound {
			continue
		}
		if err != nil {
			return connector{}, nil, err
		}
		seen := map[string]bool{}
		ids := map[string]bool{}
		for _, s := range sites {
			if !reference(s.ID) || !reference(s.InternalReference) || seen[s.InternalReference] || ids[s.ID] {
				return connector{}, nil, errManager
			}
			seen[s.InternalReference], ids[s.ID] = true, true
		}
		return c, sites, nil
	}
	return connector{}, nil, errNotFound
}

func (a *account) connector(ctx context.Context, key string, target site) (connector, error) {
	if !reference(target.Reference) {
		return connector{}, errInvalid
	}
	c, sites, err := a.networkConsole(ctx, key, target.Host)
	if err != nil {
		return connector{}, err
	}
	for _, s := range sites {
		if s.InternalReference == target.Reference {
			c.base += "/sites/" + s.ID
			return c, nil
		}
	}
	return connector{}, errNotFound
}

type lanDetails struct {
	VLANID               int
	ID, Name, Management string
	Enabled              bool
	IPv4Configuration    struct {
		HostIPAddress string
		PrefixLength  int
	}
}

func (n lanDetails) gateway() bool {
	return n.Enabled && n.Management == "GATEWAY" && !strings.EqualFold(strings.TrimSpace(n.Name), "teleport")
}

func (a *account) discoverLANs(ctx context.Context, target site) (site, error) {
	if !a.signedIn() {
		return site{}, errSession
	}
	if target.Source != "manager" || !target.CanLoadLANs || target.slot < 0 || target.slot >= maxScopes || a.scopes[target.slot] == nil {
		return site{}, errInvalid
	}
	ctx, cancel := context.WithTimeout(ctx, 45*time.Second)
	defer cancel()
	c, err := a.connector(ctx, string(a.scopes[target.slot].key), target)
	if err != nil {
		return site{}, err
	}
	lans, err := listNetwork[lanDetails](ctx, c, "/networks", "", 512)
	if err != nil {
		return site{}, err
	}
	local, err := localNetworks()
	if err != nil {
		return site{}, err
	}
	if routes, err := existingRoutes(); err == nil {
		local = append(local, routes...)
	}
	target.Routes, target.Conflicts = []string{}, []string{}
	reads := 0
	for _, n := range lans {
		if !n.gateway() {
			continue
		}
		if !reference(n.ID) || reads >= 64 {
			return site{}, errLANs
		}
		reads++
		var detail lanDetails
		if err = c.read(ctx, "/networks/"+n.ID, &detail); err != nil {
			return site{}, err
		}
		if detail.ID != n.ID || !detail.gateway() {
			return site{}, errChanged
		}
		ip := detail.IPv4Configuration
		router, err := netip.ParseAddr(ip.HostIPAddress)
		if err != nil || !router.Is4() || ip.PrefixLength < 8 || ip.PrefixLength > 30 {
			continue
		}
		p := netip.PrefixFrom(router, ip.PrefixLength).Masked()
		if lan(p) {
			if err := target.addRoute(p, local); err != nil {
				return site{}, err
			}
		}
	}
	if len(target.Routes) == 0 {
		return site{}, errLANs
	}
	slices.Sort(target.Routes)
	return target, nil
}

func (s *supervisor) networks(ctx context.Context, id string) error {
	current := slices.IndexFunc(s.sites, func(row site) bool { return row.ID == id && row.CanLoadLANs })
	if current < 0 {
		return errChanged
	}
	selected := s.sites[current]
	find := func(row site) bool {
		return row.ID == id && row.Source == "manager" && row.Host == selected.Host &&
			row.Reference == selected.Reference && row.slot == selected.slot
	}
	added := slices.IndexFunc(s.account.managed, find)
	if added < 0 || selected.slot < 0 || selected.slot >= maxScopes {
		return errChanged
	}
	managed := s.account.managed[added]
	if (selected.Source == "manager" && selected.databaseID != managed.databaseID) ||
		(selected.Source != "manager" && !selected.acceptsLANsFrom(managed)) {
		return errChanged
	}
	scope := s.account.scopes[managed.slot]
	if scope == nil {
		return errChanged
	}
	idx := slices.IndexFunc(scope.sites, find)
	if idx < 0 || scope.sites[idx].databaseID != managed.databaseID {
		return errChanged
	}
	target, err := s.account.discoverLANs(ctx, managed)
	if err != nil {
		return err
	}
	// Keep the original VPN status and identity. Forgetting this key or
	// refreshing rebuilds the selection from the independent directories.
	s.sites[current].Routes, s.sites[current].Conflicts = target.Routes, target.Conflicts
	s.account.managed[added] = target
	scope.sites[idx] = target
	return nil
}
