package main

import (
	"bytes"

	"encoding/json"
	"slices"
	"strconv"
	"strings"
)

// This optional account directory is separate from the SD-WAN directory.
// It gets the same short-lived cloud signature, never the SSO cookie or a
// Site Manager key. It cannot advertise live Teleport routes.
const accountHosts = cloudURL + "/api/v1/hosts"

func first(values ...string) string {
	for _, s := range values {
		if v := strings.TrimSpace(s); v != "" {
			return v
		}
	}
	return ""
}

// Embedded lists vary between firmware and permission levels. A count or
// an unfamiliar device shape must not invalidate the entire host directory.
// The enclosing page and every retained record still need a valid shape.
type optionalRows[T any] []T

func (items *optionalRows[T]) UnmarshalJSON(raw []byte) error {
	*items = nil
	if len(raw) == 0 || raw[0] != '[' {
		return nil
	}
	var elements []json.RawMessage
	if err := json.Unmarshal(raw, &elements); err != nil {
		return err
	}
	for _, element := range elements {
		var item T
		if !bytes.Equal(element, []byte("null")) && json.Unmarshal(element, &item) == nil {
			*items = append(*items, item)
		}
	}
	return nil
}

type fabricSite struct {
	HostID, ConsoleID string
	consoleSite
}
type consoleSite struct {
	Networks                                            optionalRows[advertisedNetwork]
	ID, SiteID, Name, SiteName, Desc, InternalReference string
	SiteReference                                       optionalText
	Meta                                                siteMetadata
	Devices                                             optionalRows[cloudDevice]
}

// Stable identity and access-control fields are strict. Optional console
// metadata varies by firmware. Ignore a non-text value without losing the
// console's identity, other applications, or the rest of the page.
type optionalText string

func (h *optionalText) UnmarshalJSON(data []byte) error {
	var value string
	if json.Unmarshal(data, &value) == nil {
		*h = optionalText(value)
	}
	return nil
}

type consoleController struct {
	Networks                optionalRows[advertisedNetwork]
	Name, Application, Type optionalText
	Sites                   optionalRows[consoleSite]
	Devices                 optionalRows[cloudDevice]
}

type applications struct {
	network []consoleController
	other   bool
}

// Some consoles report an array of names or objects. Others key their
// application details by name. Only the Network application's sites and
// devices belong in this view.
func (apps *applications) UnmarshalJSON(raw []byte) error {
	add := func(name string, item json.RawMessage) {
		var c consoleController
		if len(item) == 0 || bytes.Equal(item, []byte("null")) || bytes.Equal(item, []byte("false")) {
			return
		}
		if item[0] == '"' && name == "" {
			_ = json.Unmarshal(item, &name)
		} else if item[0] == '{' {
			if json.Unmarshal(item, &c) != nil {
				return
			}
			name = first(name, string(c.Name), string(c.Application), string(c.Type))
		} else if !bytes.Equal(item, []byte("true")) {
			return
		}
		switch strings.ToLower(strings.TrimSpace(name)) {
		case "network":
			apps.network = append(apps.network, c)
		case "protect", "access", "talk", "connect", "innerspace":
			apps.other = true
		}
	}
	switch raw[0] {
	case '[':
		var items []json.RawMessage
		if err := json.Unmarshal(raw, &items); err != nil {
			return err
		}
		for _, item := range items {
			add("", item)
		}
	case '{':
		var items map[string]json.RawMessage
		if err := json.Unmarshal(raw, &items); err != nil {
			return err
		}
		for name, item := range items {
			add(name, item)
		}
	case '"':
		add("", raw)
	}
	return nil
}

type consoleHardware struct{ Shortname, Model, Name optionalText }

func (h *consoleHardware) UnmarshalJSON(raw []byte) error {
	if len(raw) > 0 && raw[0] == '{' {
		type fields consoleHardware
		return json.Unmarshal(raw, (*fields)(h))
	}
	return nil
}

type consoleMetadata struct {
	Networks                                    optionalRows[advertisedNetwork]
	Name, Hostname, Model, Shortname            optionalText
	DeviceName, ConsoleName, DisplayName, Alias optionalText
	Hardware                                    consoleHardware
	Controllers, Apps, Applications             applications
	Sites                                       optionalRows[consoleSite]
	Devices                                     optionalRows[cloudDevice]
}

func (m *consoleMetadata) UnmarshalJSON(raw []byte) error {
	// Decode at most one string wrapper around optional metadata. Identity
	// and access flags are always read from the outer record.
	if raw[0] == '"' {
		var value string
		if json.Unmarshal(raw, &value) != nil {
			return nil
		}
		raw = bytes.TrimSpace([]byte(value))
		if !json.Valid(raw) {
			return nil
		}
	}
	if raw[0] != '{' {
		return nil
	}
	type fields consoleMetadata
	return json.Unmarshal(raw, (*fields)(m))
}

type consoleHost struct {
	Fabric json.RawMessage

	Networks                                    optionalRows[advertisedNetwork]
	ID, HostID, ConnectionID                    string
	DeviceName, ConsoleName, DisplayName, Alias optionalText
	Name, HostName, Model, Type, Shortname      optionalText
	IsBlocked                                   bool
	Hardware                                    consoleHardware
	Sites                                       optionalRows[consoleSite]
	Controllers, Apps, Applications             applications
	Devices                                     optionalRows[cloudDevice]
	ReportedState, UserData                     consoleMetadata
}

func (h consoleHost) identity() string { return first(h.HostID, h.ConnectionID, h.ID) }
func (h consoleHost) label() string {
	s, u := h.ReportedState, h.UserData
	for _, name := range []optionalText{s.Name, h.HostName, h.Name, s.Hostname, s.ConsoleName, s.DeviceName, h.ConsoleName, h.DeviceName,
		u.ConsoleName, u.DeviceName, u.Hostname, u.Name, h.Alias, s.Alias, u.Alias, h.DisplayName, s.DisplayName} {
		if label := labelText(string(name)); label != "" && label != h.identity() {
			return label
		}
	}
	return ""
}

func singleSiteAppliance(model string) bool {
	model = compactModel(model)
	for _, prefix := range []string{"UDM", "UDR", "UDW", "UCG", "UX7", "EFG", "UNIFICLOUDGATEWAY", "CLOUDGATEWAY", "DREAMMACHINE", "DREAMROUTER", "UNIFIDREAMMACHINE", "UNIFIDREAMROUTER"} {
		if strings.HasPrefix(model, prefix) {
			return true
		}
	}
	return model == "UX" || model == "UNIFIEXPRESS"
}

func consoleRows(data []byte) ([]consoleHost, error) {
	raw := bytes.TrimSpace(data)
	var elements []json.RawMessage
	for depth := 0; depth < 3; depth++ {
		if len(raw) == 0 {
			break
		}
		if raw[0] == '[' {
			if json.Unmarshal(raw, &elements) != nil || len(elements) > maxSites {
				return nil, errDirectory
			}
			// Retain the count of unreadable rows without retaining their body.
			hosts := make([]consoleHost, len(elements))
			for i, element := range elements {
				if json.Unmarshal(element, &hosts[i]) != nil {
					hosts[i] = consoleHost{}
				}
			}
			return hosts, nil
		}
		var page struct{ Data, Hosts, Items, Devices json.RawMessage }
		if json.Unmarshal(raw, &page) != nil {
			break
		}
		raw = page.Hosts
		if len(raw) == 0 {
			raw = page.Data
			if len(raw) == 0 {
				raw = page.Items
				if len(raw) == 0 {
					raw = page.Devices
				}
			}
		}
	}
	return nil, errDirectory
}

type consoleCounts struct {
	AccountLANs lanCounts `json:"account_lans"`
	Rows        int       `json:"account_rows"`
	Unreadable  int       `json:"unreadable"`
	Blocked     int       `json:"blocked"`
	Other       int       `json:"other"`
}

type consoleCatalog struct {
	named, mixed, singleMissing int
	deviceNames                 map[string]string
	gateways                    map[string]bool
	blocked                     map[string]bool
	counts                      consoleCounts
	skipped                     int
	sites                       []site
	devices                     []cloudSwitch
}

func (catalog *consoleCatalog) collect(h consoleHost, source string) error {
	host, label := h.identity(), h.label()
	catalog.counts.Rows++
	if catalog.counts.Rows > maxSites {
		return errDirectory
	}
	if h.IsBlocked {
		if identifier(host) {
			if catalog.blocked == nil {
				catalog.blocked = make(map[string]bool)
			}
			catalog.blocked[host] = true
		}
		catalog.counts.Blocked++
		return nil
	}
	if !identifier(host) {
		catalog.counts.Unreadable++
		return nil
	}
	state := h.ReportedState
	model := first(string(state.Hardware.Shortname), string(state.Hardware.Model), string(h.Hardware.Shortname), string(h.Hardware.Model),
		string(h.Shortname), string(h.Model), string(state.Shortname), string(state.Model), string(state.Hardware.Name), string(h.Hardware.Name),
		string(h.UserData.Hardware.Shortname), string(h.UserData.Hardware.Model), string(h.UserData.Shortname), string(h.UserData.Model))
	kind := strings.ToLower(strings.TrimSpace(string(h.Type)))
	appliance := singleSiteAppliance(model) && kind != "network-server" && kind != "protect"
	entries := slices.Concat(h.Sites, state.Sites, h.UserData.Sites)
	devices := slices.Concat(h.Devices, state.Devices, h.UserData.Devices)
	// A Fabric can include sibling gateways. An explicit console identity
	// is mandatory, even when every member happens to use "default".
	var fabric struct{ Sites optionalRows[fabricSite] }
	if len(h.Fabric) > 0 {
		_ = json.Unmarshal(h.Fabric, &fabric)
	}
	for _, m := range fabric.Sites {
		if first(m.HostID, m.ConsoleID) != host || (m.ConsoleID != "" && m.ConsoleID != host) || !reference(first(m.InternalReference, string(m.SiteReference), m.Meta.Name)) {
			continue
		}
		entries = append(entries, m.consoleSite)
	}
	flat := slices.Concat(h.Networks, state.Networks, h.UserData.Networks)

	network := appliance || len(entries) > 0 || kind == "network-server" || kind == "network"
	other := kind == "protect" || strings.HasPrefix(compactModel(model), "UNVR")
	for _, apps := range []*applications{&h.Controllers, &h.Apps, &h.Applications, &state.Controllers, &state.Apps, &state.Applications, &h.UserData.Controllers, &h.UserData.Apps, &h.UserData.Applications} {
		other = other || apps.other
		for _, c := range apps.network {
			network = true
			entries = append(entries, c.Sites...)
			devices = append(devices, c.Devices...)
			flat = append(flat, c.Networks...)
		}
	}
	if network && other {
		catalog.mixed++
	}
	if label != "" {
		catalog.named++
	}
	before := len(catalog.devices)
	if gateway, ok := gatewayDevice(devices); ok && kind != "network-server" && kind != "protect" && model == "" {
		label = first(label, labelText(gateway.Name))
		appliance, network = true, true
	}
	if err := catalog.addDevices(host, label, "", "", devices); err != nil {
		return err
	}
	if !network && before == len(catalog.devices) {
		// A sparse console can be displayed for matching.
		// It is never assigned a default Network path or marked online.
		if other || kind == "access" || kind == "talk" || kind == "connect" || kind == "innerspace" ||
			!(kind == "" || kind == "unifi-os" || kind == "ucore" || kind == "console" || (source == "account" && consoleAddress(host))) {
			catalog.counts.Other++
			return nil
		}
	}
	// Additional UniFi apps on a Network console do not make it a
	// shared Network server. Never use a suggestion as a live VPN target.
	standalone := source == "account" && kind != "network-server" && kind != "protect" && !strings.HasPrefix(compactModel(model), "UNVR") && (network || !other)
	if len(entries) == 0 {
		// Only integrated gateways have a known single Network site.
		// Keep other consoles visible without guessing a path.
		row := newSite(host, "default", label)
		row.Source, row.consoleOnly = source, true
		row.sharedServer = kind == "network-server"
		if appliance {
			row.gatewayModel = labelText(model)
			row.inventoryNetworks(flat)
		}
		row.NetworkServer = kind == "network-server"
		if !appliance {
			row.Reference, row.Source, row.ID = "", "unresolved", targetID(host, "console:")
			row.CanMatch = standalone
		}
		catalog.sites = append(catalog.sites, row)
	}
	for i, e := range entries {
		ref, db := first(e.InternalReference, string(e.SiteReference), e.Meta.Name), first(e.SiteID, e.ID)
		if !identifier(db) {
			db = ""
		}
		if ref == "" && (e.SiteName == "default" || e.SiteID == "default") {
			ref = "default"
		}
		explicit := reference(ref)
		if ref == "" && (e.Name == "default" || (appliance && len(entries) == 1)) {
			ref = "default"
		}
		name := siteLabel(label, first(e.Meta.Desc, e.Desc, e.SiteName, e.Name, ref))
		row := newSite(host, ref, name)
		row.databaseID, row.Source = db, source
		row.sharedServer = kind == "network-server" || len(entries) > 1
		row.NetworkServer = kind == "network-server"
		// A URL or default-site suggestion cannot supply routes. Accept
		// only explicitly scoped Network records with routing permission.
		if source == "account" && len(e.Networks) > 0 && explicit {
			row.AccountNetworks = true
			if err := row.addNetworks(e.Networks, nil); err != nil {
				return err
			}
			catalog.counts.AccountLANs.add(row.networkCounts)
		} else if source == "account" {
			catalog.counts.AccountLANs.Unscoped += len(e.Networks)
		}
		if explicit && source != "account" {
			row.inventoryNetworks(e.Networks)
		}
		if appliance && len(entries) == 1 && ref == "default" {
			row.gatewayModel = labelText(model)
			row.inventoryNetworks(flat)
		}
		if !reference(ref) {
			row.Reference, row.Source = "", "unresolved"
			row.ID = targetID(host, "database:"+first(db, "unknown:"+strconv.Itoa(i)))
			if ref == "" && len(entries) == 1 && standalone && consoleAddress(host) {
				catalog.singleMissing++
				row.CanMatch = true
			}
		}
		catalog.sites = append(catalog.sites, row)
		if err := catalog.addDevices(host, label, db, row.Reference, e.Devices); err != nil {
			return err
		}
	}
	if len(catalog.sites) > maxSites {
		return errDirectory
	}
	return nil
}

func siteLabel(host, name string) string {
	if strings.EqualFold(name, "default") || name == host {
		return host
	}
	if host != "" && name != "" {
		return host + " · " + name
	}
	return first(name, host)
}

// A console-shaped address is enough to offer a draft link, never to
// infer the Network site, availability, or permission to connect.
func consoleAddress(host string) bool {
	id, suffix, ok := strings.Cut(host, ":")
	if !ok || (len(id) != 60 && len(id) != 64) || len(suffix) > 10 {
		return false
	}
	for _, ch := range id {
		if !strings.ContainsRune("0123456789abcdefABCDEF", ch) {
			return false
		}
	}
	_, err := strconv.ParseUint(suffix, 10, 32)
	return err == nil
}

// A host placeholder is useful only in the absence of site-specific rows.
// Never conflate consoles just because their labels or private subnets match.
func mergeDirectory(automatic, consoles, managed, links []site) ([]site, error) {
	// Only a user-confirmed default may replace a sole, reference-less
	// Network record. Retain its database id for switch attribution only.
	confirmed := map[string]int{}
	conflicting := map[string]bool{}
	for i, l := range links {
		if l.Reference == "default" {
			confirmed[l.Host] = i
		}
	}
	for _, set := range [][]site{automatic, managed, links} {
		for _, s := range set {
			if s.Reference != "default" {
				delete(confirmed, s.Host)
				if !s.consoleOnly {
					conflicting[s.Host] = true
				}
			}
		}
	}
	links = slices.Clone(links)
	known := map[string]bool{}
	servers := map[string]bool{}
	for _, s := range consoles {
		if s.NetworkServer {
			servers[s.Host] = true
		}
	}
	identified := map[string]bool{}
	type siteKey struct{ host, db string }
	resolved := map[siteKey]bool{}
	for _, set := range [][]site{automatic, managed, consoles} {
		for _, s := range set {
			if !s.consoleOnly {
				known[s.Host] = true
			} else if s.Reference != "" {
				identified[s.Host] = true
			}
			if s.databaseID != "" && s.Reference != "" && !s.implicitDefault {
				resolved[siteKey{s.Host, s.databaseID}] = true
			}
		}
	}
	extra := slices.Concat(managed, consoles)
	for i, s := range extra {
		if conflicting[s.Host] {
			extra[i].CanMatch = false
		}
	}
	extra = slices.DeleteFunc(extra, func(s site) bool {
		// An exact dashboard link only changes the web address. Keep
		// the account's matching gateway row, including its display name.
		if _, linked := confirmed[s.Host]; s.consoleOnly && (conflicting[s.Host] || (s.Reference == "" && linked)) {
			return true
		}
		if i, ok := confirmed[s.Host]; ok && s.CanMatch && !s.consoleOnly {
			links[i].databaseID = s.databaseID
			return true
		}
		return (s.consoleOnly && (known[s.Host] || (s.Reference == "" && identified[s.Host]))) ||
			(s.Source == "unresolved" && s.databaseID != "" && resolved[siteKey{s.Host, s.databaseID}])
	})
	joined, err := combine(nil, extra)
	if err != nil {
		return nil, err
	}
	rows, err := inventory(automatic, joined, links)
	if err == nil && len(servers) > 0 {
		explicit := map[string]bool{}
		for _, l := range links {
			explicit[l.ID] = true
		}
		for i, s := range rows {
			if servers[s.Host] && !explicit[s.ID] {
				rows[i].NetworkServer = true
			}
		}
	}
	return rows, err
}
