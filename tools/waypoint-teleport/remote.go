package main

import (
	"context"
	"encoding/json"
	"net/netip"
	"slices"
	"time"
)

// The UI Account console list is independent of the VPN and host lists.
// Use only the existing short-lived account grant and a fixed read endpoint.
const remoteConsoles = cloudURL + "/devices?type=ucore&withUserData=true"

type remoteReport struct {
	RemoteLANs       lanCounts `json:"remote_lans"`
	Named            int       `json:"remote_named"`
	Mixed            int       `json:"remote_mixed"`
	SingleMissing    int       `json:"remote_single_missing"`
	RemoteRows       int       `json:"remote_rows"`
	Pages            int       `json:"remote_pages"`
	Added            int       `json:"remote_added"`
	RemoteUnreadable int       `json:"remote_unreadable"`
	Issue            string    `json:"remote_issue,omitempty"`
}

func (a *account) readConsoles(ctx context.Context, g grant, endpoint string) (consoleCatalog, int, error) {
	ctx, cancel := context.WithTimeout(ctx, 9*time.Second)
	defer cancel()
	read := func(ctx context.Context, url string) ([]byte, error) {
		status, body, err := send(ctx, a.api, url, nil, &g)
		if err != nil {
			return nil, err
		}
		if status != 200 {
			clear(body)
			if status == 401 || status == 403 {
				return nil, errKey
			}
			if status == 404 || status == 410 {
				return nil, errNotFound
			}
			return nil, errDirectory
		}
		return body, nil
	}
	var catalog consoleCatalog
	var n int
	err := pages(ctx, endpoint, read, func(body []byte) error {
		hosts, err := consoleRows(body)
		if err != nil {
			return err
		}
		n++
		for _, h := range hosts {
			if err := catalog.collect(h, "account"); err != nil {
				return err
			}
		}
		return nil
	})
	if err == nil {
		catalog.sites, err = combine(nil, catalog.sites)
	}
	if err != nil {
		return consoleCatalog{}, n, err
	}
	if slices.ContainsFunc(catalog.sites, func(s site) bool { return len(s.Routes) > 0 }) {
		local, localErr := localNetworks()
		if routes, routeErr := existingRoutes(); routeErr == nil {
			local = append(local, routes...)
		}
		for i, s := range catalog.sites {
			for _, cidr := range s.Routes {
				if localErr != nil || overlaps(netip.MustParsePrefix(cidr), local) {
					catalog.sites[i].Conflicts = append(catalog.sites[i].Conflicts, cidr)
				}
			}
		}
	}
	return catalog, n, nil
}

// A management console returned by the device directory can have its own
// deviceId, while the nested reported state holds the name and model.
func (h *consoleHost) UnmarshalJSON(raw []byte) error {
	type plain consoleHost
	type shadow struct {
		Reported consoleMetadata
	}
	// State also occurs as a status string. Decode that optional field separately.
	var record struct {
		plain
		DeviceID, ConsoleID string
		State               json.RawMessage
		Shadow              json.RawMessage
		Reported            consoleMetadata
	}
	if err := json.Unmarshal(raw, &record); err != nil {
		return err
	}
	*h = consoleHost(record.plain)
	if h.HostID == "" && h.ConnectionID == "" {
		h.ID = first(record.ConsoleID, h.ID, record.DeviceID)
	}
	var stateData shadow
	var deviceShadow struct{ State shadow }
	// Some records wrap the same reported state in a device shadow.
	// Select one envelope so repeated site arrays don't imply siblings.
	state := record.Reported
	if len(record.State) > 0 && record.State[0] == '{' && json.Unmarshal(record.State, &stateData) == nil && stateData.Reported.present() {
		state = stateData.Reported
	} else if len(record.Shadow) > 0 && record.Shadow[0] == '{' && json.Unmarshal(record.Shadow, &deviceShadow) == nil && deviceShadow.State.Reported.present() {
		state = deviceShadow.State.Reported
	}
	if state.present() {
		if h.label() == "" {
			h.Name = optionalText(first(string(state.Name), string(state.Hostname), string(state.ConsoleName), string(state.DeviceName), string(state.Alias), string(state.DisplayName)))
		}
		if h.Model == "" {
			h.Model = optionalText(first(string(state.Hardware.Shortname), string(state.Hardware.Model), string(state.Model), string(state.Shortname)))
		}
		h.Sites = append(h.Sites, state.Sites...)
		h.Devices = append(h.Devices, state.Devices...)
		h.Networks = append(h.Networks, state.Networks...)
		for _, apps := range []applications{state.Controllers, state.Applications, state.Apps} {
			h.Controllers.network = append(h.Controllers.network, apps.network...)
			h.Controllers.other = h.Controllers.other || apps.other
		}
	}
	return nil
}

func (m consoleMetadata) present() bool {
	return m.Name != "" || m.Hostname != "" || m.DeviceName != "" || m.ConsoleName != "" || m.Alias != "" || m.DisplayName != "" ||
		m.Model != "" || m.Shortname != "" || m.Hardware.Shortname != "" || m.Hardware.Model != "" || len(m.Sites)+len(m.Devices)+len(m.Networks) > 0 ||
		len(m.Controllers.network)+len(m.Applications.network)+len(m.Apps.network) > 0 || m.Controllers.other || m.Applications.other || m.Apps.other
}

func (a *account) refreshConsoles(ctx context.Context, g grant) {
	base, pagesRead, err := a.readConsoles(ctx, g, accountHosts)
	a.accountIssue = issue(err)
	a.hostPages = pagesRead
	a.consoleCounts = base.counts
	a.blocked = base.blocked
	a.consoles, a.consoleSwitches = base.sites, base.devices
	a.remoteReport = remoteReport{}
	if err == errLimit {
		a.remoteReport.Issue = "limited"
		return
	}
	remote, n, readErr := a.readConsoles(ctx, g, remoteConsoles)
	a.remoteReport = remoteReport{RemoteRows: remote.counts.Rows, RemoteUnreadable: remote.counts.Unreadable, Pages: n, Issue: issue(readErr)}
	a.remoteReport.Named, a.remoteReport.Mixed, a.remoteReport.SingleMissing = remote.named, remote.mixed, remote.singleMissing
	a.remoteReport.RemoteLANs = remote.counts.AccountLANs
	if readErr != nil {
		return
	}
	if a.blocked == nil {
		a.blocked = map[string]bool{}
	}
	for host := range remote.blocked {
		a.blocked[host] = true
	}
	drop := func(s site) bool { return a.blocked[s.Host] }
	blockedDevice := func(d cloudSwitch) bool { return a.blocked[d.Host] }
	a.consoles = slices.DeleteFunc(a.consoles, drop)
	a.consoleSwitches = slices.DeleteFunc(a.consoleSwitches, blockedDevice)
	remote.sites = slices.DeleteFunc(remote.sites, drop)
	remote.devices = slices.DeleteFunc(remote.devices, blockedDevice)

	known := map[string]bool{}
	shared := map[string]bool{}
	labels := map[string]string{}
	for _, s := range a.consoles {
		known[s.Host] = true
	}
	all := slices.Concat(a.consoles, remote.sites)
	// One database-only Network record can be matched by its owner.
	// Two distinct records across the two feeds are ambiguous.
	record := map[string]string{}
	for _, s := range all {
		if s.sharedServer || (!s.consoleOnly && !s.CanMatch && s.Reference != "default") {
			shared[s.Host] = true
		}
		if !s.consoleOnly {
			if prev, ok := record[s.Host]; ok && prev != s.ID {
				shared[s.Host] = true
			}
			record[s.Host] = s.ID
		}
		if s.Name != s.Host && s.consoleOnly {
			labels[s.Host] = s.Name
		}
	}
	// Never promote a shared host to default because another feed omitted its sites.
	all = slices.DeleteFunc(all, func(s site) bool { return shared[s.Host] && s.consoleOnly && s.Reference != "" })
	for i, s := range all {
		if shared[s.Host] {
			all[i].CanMatch = false
		}
		if s.Name == s.Host && labels[s.Host] != "" {
			all[i].Name = labels[s.Host]
		}
	}
	joined, mergeErr := mergeDirectory(nil, all, nil, nil)
	if mergeErr != nil || len(joined) > maxSites {
		a.remoteReport.Issue = "unavailable"
		return
	}
	for _, s := range joined {
		if !known[s.Host] {
			a.remoteReport.Added++
			known[s.Host] = true
		}
	}
	a.consoles = joined
	a.consoleSwitches = append(a.consoleSwitches, remote.devices...)
}
