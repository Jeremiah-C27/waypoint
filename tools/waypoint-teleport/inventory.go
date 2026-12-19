package main

import (
	"context"
	"encoding/json"
	"errors"
	"slices"
	"time"
)

const maxScopes = 8
const managedIdentity = managerURL + "/whoami"

var errDuplicateKey = errors.New("duplicate_key")

type inventoryReport struct {
	VPNLANs lanCounts `json:"vpn_lans"`
	remoteReport
	HostPages  int           `json:"host_pages"`
	Links      []linkInfoRow `json:"links,omitempty"`
	SavedLinks int           `json:"saved_links,omitempty"`
	LinkIssue  bool          `json:"link_issue,omitempty"`
	consoleCounts
	Subject      string        `json:"subject,omitempty"`
	VPN          int           `json:"vpn"`
	Account      int           `json:"account"`
	Managed      int           `json:"managed"`
	VPNIssue     string        `json:"vpn_issue,omitempty"`
	AccountIssue string        `json:"account_issue,omitempty"`
	Scopes       []scopeReport `json:"scopes"`
	Switches     []cloudSwitch `json:"switches"`
	Truncated    bool          `json:"truncated,omitempty"`
}

type scopeReport struct {
	Consoles     int    `json:"consoles"`
	Skipped      int    `json:"skipped,omitempty"`
	Network      *bool  `json:"network,omitempty"`
	NetworkHosts *int   `json:"network_hosts,omitempty"`
	Slot         int    `json:"slot"`
	Kind         string `json:"kind,omitempty"`
	Sites        int    `json:"sites"`
	Switches     int    `json:"switches"`
	SiteIssue    string `json:"site_issue,omitempty"`
	DeviceIssue  string `json:"device_issue,omitempty"`
	Partial      bool   `json:"partial,omitempty"`
}

type managerScope struct {
	key     []byte
	sites   []site
	devices []cloudSwitch
	summary scopeReport
}

type inventoryState struct {
	remoteReport
	hostPages              int
	blocked                map[string]bool
	savedLinks             []site
	linksLoaded, linkIssue bool
	consoleCounts
	subject                      string
	vpnTruncated                 bool
	consoles                     []site
	consoleSwitches, vpnSwitches []cloudSwitch
	accountIssue, vpnIssue       string
	scopes                       [maxScopes]*managerScope
}

func (i *inventoryState) close() {
	for _, scope := range i.scopes {
		if scope != nil {
			clear(scope.key)
		}
	}
	*i = inventoryState{}
}

func issue(err error) string {
	switch err {
	case nil:
		return ""
	case errKey:
		return "denied"
	case errLimit:
		return "limited"
	default:
		return "unavailable"
	}
}

func (a *account) report(rows []site) *inventoryReport {
	report := &inventoryReport{remoteReport: a.remoteReport, HostPages: a.hostPages, SavedLinks: len(a.savedLinks), LinkIssue: a.linkIssue, consoleCounts: a.consoleCounts, Subject: a.subject, VPN: len(a.automatic), Account: len(a.consoles), Managed: len(a.managed), AccountIssue: a.accountIssue, VPNIssue: a.vpnIssue, Scopes: []scopeReport{}}
	for _, s := range a.scopes {
		if s != nil {
			report.Scopes = append(report.Scopes, s.summary)
		}
	}
	for _, s := range a.automatic {
		report.VPNLANs.add(s.networkCounts)
	}
	report.Links = a.linkRows()
	report.Switches, report.Truncated = a.switches(rows)
	report.Truncated = report.Truncated || a.vpnTruncated
	return report
}

func (a *account) keyAccess(ctx context.Context, key string) managerAccess {
	ctx, cancel := context.WithTimeout(ctx, 4*time.Second)
	defer cancel()
	var result managerAccess
	data, err := a.managerRead(ctx, key, managedIdentity)
	if err != nil {
		return result
	}
	defer clear(data)
	var r struct {
		Data struct {
			Key       struct{ Type string }
			Grants    struct{ Hosts *hostGrant }
			KeyGrants []struct {
				Surface string
				Hosts   *hostGrant
			}
			Reach []struct {
				Surface      string
				Allowed      bool
				Applications []string
			}
		}
	}
	if json.Unmarshal(data, &r) == nil {
		switch r.Data.Key.Type {
		case "ORG":
			result.kind = "organization"
		case "SITE_MANAGER":
			result.kind = "personal"
		}
		for _, access := range r.Data.Reach {
			if access.Surface == "connector" {
				allowed := access.Allowed && slices.Contains(access.Applications, "network")
				result.network = &allowed
				if !allowed {
					break
				}
			}
		}
		if result.network != nil && *result.network {
			grant := r.Data.Grants.Hosts
			for _, g := range r.Data.KeyGrants {
				if g.Surface == "connector" {
					grant = g.Hosts
					break
				}
			}
			if grant != nil && grant.Wildcard != nil && !*grant.Wildcard && grant.Count != nil && *grant.Count >= 0 && *grant.Count <= 1_000_000 {
				result.hosts = grant.Count
			}
		}
	}
	return result
}

// /devices can supply a host name and an integrated gateway when the
// corresponding /hosts record is sparse. Keep explicit site rows intact.
func (c *consoleCatalog) supplementSites(sites []site, blocked map[string]bool) []site {
	seen := make(map[string]bool)
	for i, s := range sites {
		seen[s.Host] = true
		if label := c.deviceNames[s.Host]; s.Name == s.Host && label != "" {
			sites[i].Name = label
		}
		if s.consoleOnly && !s.sharedServer && s.Reference == "" && c.gateways[s.Host] && !blocked[s.Host] {
			sites[i].ID, sites[i].Reference, sites[i].Source = s.Host, "default", "manager"
		}
	}
	for host := range c.gateways {
		if !seen[host] && !blocked[host] && len(sites) < maxSites {
			row := newSite(host, "default", c.deviceNames[host])
			row.Source, row.consoleOnly = "manager", true
			sites = append(sites, row)
		}
	}
	return sites
}

// Keep site and device grants independent. A missing optional capability
// must not turn a complete, useful directory into an empty account.
func (a *account) readScope(ctx context.Context, key string, slot int) (*managerScope, error) {
	ctx, cancel := context.WithTimeout(ctx, 45*time.Second)
	defer cancel()
	catalog, siteErr := a.managerSites(ctx, key)
	sites := catalog.sites
	if siteErr == errKey && !keyOK(key) {
		return nil, siteErr
	}
	var devices []cloudSwitch
	var deviceErr error
	if siteErr == errLimit {
		if len(sites) == 0 {
			return nil, siteErr
		}
		// The sites request finished, then console metadata was rate limited.
		siteErr, deviceErr = nil, errLimit
	} else {
		var groups consoleCatalog
		groups, deviceErr = a.managerDevices(ctx, key)
		if deviceErr == nil && siteErr == nil {
			sites = groups.supplementSites(sites, catalog.blocked)
		}
		// A failed device page invalidates that list only. Embedded
		// switches came from a separate, complete hosts response.
		devices = append(groups.devices, catalog.devices...)
		catalog.skipped += groups.skipped
	}
	if len(sites) == 0 && len(devices) == 0 {
		if siteErr != nil {
			return nil, siteErr
		}
		if deviceErr != nil {
			return nil, deviceErr
		}
		if catalog.skipped > 0 {
			return nil, errManager
		}
		return nil, errNoSites
	}
	summary := scopeReport{Slot: slot, Skipped: catalog.skipped, SiteIssue: issue(siteErr), DeviceIssue: issue(deviceErr)}
	if deviceErr != errLimit {
		access := a.keyAccess(ctx, key)
		summary.Kind, summary.Network, summary.NetworkHosts = access.kind, access.network, access.hosts
		// /devices and the Network connector have independent grants. Only
		// read the latter for explicitly permitted Network access and for
		// hosts returned under the same key. Keep /devices errors visible.
		if !a.background && access.network != nil && *access.network && len(sites) > 0 && (deviceErr == nil || deviceErr == errKey) {
			sites, devices, summary.Partial = a.completeNetwork(ctx, key, sites, devices)
		}
	}
	hosts := map[string]bool{}
	for i := range sites {
		sites[i].slot = slot
		sites[i].CanLoadLANs = sites[i].Source == "manager" && (summary.Network == nil || *summary.Network)
		hosts[sites[i].Host] = true
	}
	summary.Consoles = len(hosts)
	unique := map[[2]string]bool{}
	for _, d := range devices {
		unique[[2]string{d.Host, d.ID}] = true
	}
	summary.Sites, summary.Switches = len(sites), min(maxSwitches, len(unique))
	return &managerScope{key: []byte(key), sites: sites, devices: devices, summary: summary}, nil
}

func (a *account) list(ctx context.Context) ([]site, error) {
	g, err := a.credentials(ctx)
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithTimeout(ctx, 52*time.Second)
	defer cancel()
	a.vpnSwitches, a.vpnTruncated = nil, false
	automatic, vpnErr := a.vpnDirectory(ctx, g)
	a.automatic, a.vpnIssue = automatic, issue(vpnErr)
	a.refreshConsoles(ctx, g)
	if !a.linksLoaded {
		a.linksLoaded = true
		saved, err := a.readLinks(a.subject)
		if err != nil {
			a.linkIssue = true
		} else {
			a.savedLinks, a.links = saved, saved
		}
	}
	// On reload discard stale inventory. A transient failure retains the
	// key for an explicit retry but never keeps its old sites or devices.
	var scopes [maxScopes]*managerScope
	var problem error
	for slot, old := range a.scopes {
		if old == nil {
			continue
		}
		entry, err := a.readScope(ctx, string(old.key), slot)
		if err != nil {
			if problem == nil {
				problem = err
			}
			if err != errKey {
				entry = &managerScope{key: slices.Clone(old.key), summary: scopeReport{Slot: slot, Kind: old.summary.Kind, SiteIssue: issue(err), DeviceIssue: issue(err)}}
			}
		}
		scopes[slot] = entry
	}
	rows, err := a.compose(scopes, a.links)
	if err != nil {
		// A conflicting supplemental source must not suppress the original
		// VPN directory or retain permissions from a previous refresh.
		for _, scope := range scopes {
			if scope != nil {
				clear(scope.key)
			}
		}
		a.consoles, a.consoleSwitches, a.accountIssue = nil, nil, "unavailable"
		a.consoleCounts = consoleCounts{}
		rows, _ = a.compose([maxScopes]*managerScope{}, a.links)
		return rows, err
	}
	if vpnErr != nil && len(rows) == 0 {
		return rows, vpnErr
	}
	return rows, problem
}
