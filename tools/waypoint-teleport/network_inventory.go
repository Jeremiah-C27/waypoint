package main

import (
	"context"
	"slices"
	"time"
)

// Host grants are aggregate counts in /whoami. They are not an identity
// map, and a wildcard count of zero does not mean zero accessible sites.
type hostGrant struct {
	Wildcard *bool
	Count    *int
}

type managerAccess struct {
	kind    string
	network *bool
	hosts   *int
}

// A Site Manager device record can be missing its site, or /devices can
// omit a console entirely. Only use the documented Network integration when
// /whoami explicitly reports Network connector access for this key.
func (a *account) completeNetwork(ctx context.Context, key string, sites []site, devices []cloudSwitch) ([]site, []cloudSwitch, bool) {
	ctx, cancel := context.WithTimeout(ctx, 12*time.Second)
	defer cancel()
	byHost := map[string][]site{}
	for _, s := range sites {
		byHost[s.Host] = append(byHost[s.Host], s)
	}
	have := map[string]bool{}
	incomplete := map[string]bool{}
	for _, d := range devices {
		have[d.Host] = true
		if d.match(byHost[d.Host]) == "" || d.Address == "" {
			incomplete[d.Host] = true
		}
	}
	var targets []string
	for host, rows := range byHost {
		if !have[host] || incomplete[host] || slices.ContainsFunc(rows, func(s site) bool { return s.Reference == "" || s.consoleOnly }) {
			targets = append(targets, host)
		}
	}
	slices.Sort(targets)
	// Prefer known shared consoles to hosts with no evidence of a switch.
	slices.SortStableFunc(targets, func(left, right string) int {
		if incomplete[left] == incomplete[right] {
			return 0
		}
		if incomplete[left] {
			return -1
		}
		return 1
	})
	// Keep optional work bounded on large estates and stop at a rate limit.
	budget := 32
	partial := false
	var additional []site
	resolved := map[string]bool{}
	var found consoleCatalog
	for _, host := range targets {
		if ctx.Err() != nil || budget <= 0 {
			partial = true
			break
		}
		budget--
		c, local, err := a.networkConsole(ctx, key, host)
		if err != nil {
			partial = true
			if err == errLimit {
				break
			}
			continue
		}
		known := map[string]bool{}
		for _, s := range byHost[host] {
			if !s.consoleOnly {
				known[s.Reference] = true
			}
		}
		// A local Network site ID is a UUID, distinct from Site Manager's
		// siteId. A match requires the exact internalReference on this host.
		for _, entry := range local {
			if !known[entry.InternalReference] {
				if len(sites)+len(additional) >= maxSites {
					partial = true
					break
				}
				row := newSite(host, entry.InternalReference, first(entry.Name, entry.InternalReference))
				row.Source = "manager"
				additional = append(additional, row)
				resolved[host] = true
			}
		}
		// Persist the complete site page even if a later device read fails.
		for _, entry := range local {
			if budget <= 0 || ctx.Err() != nil {
				partial = true
				break
			}
			budget--
			rows, err := listNetwork[cloudDevice](ctx, c, "/sites/"+entry.ID+"/devices", "", maxSwitches)
			if err != nil {
				partial = true
				if err == errLimit {
					budget = 0
					break
				}
				continue
			}
			for i := range rows {
				rows[i].SiteID, rows[i].InternalReference = "", ""
			}
			if err := found.addDevices(host, entry.Name, "", entry.InternalReference, rows); err != nil {
				partial = true
				budget = 0
				break
			}
		}
	}
	if len(additional) > 0 {
		sites = append(sites, additional...)
		sites = slices.DeleteFunc(sites, func(row site) bool {
			return row.consoleOnly && resolved[row.Host]
		})
	}
	return sites, append(devices, found.devices...), partial
}
