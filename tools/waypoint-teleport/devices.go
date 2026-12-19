package main

import (
	"context"
	"encoding/hex"
	"encoding/json"
	"net/netip"
	"slices"
	"strings"
	"unicode"
)

const managedDevices = managerURL + "/devices?pageSize=100"
const maxSwitches = 4096

// Deliberately decode just the fields used in the switch picker. A gateway
// may expose switching features too. Never infer a switch from its nickname.
type cloudDevice struct {
	ID, Mac, MacAddress, Name, Model, Shortname, Type, ProductLine string
	IP, IPAddress, SiteID, InternalReference                       string
	LegacySite                                                     string `json:"site_id"`
	LegacyID                                                       string `json:"_id"`
	Status, Version, FirmwareVersion                               optionalText
	State                                                          deviceState
	Adopted                                                        *bool
	Disabled                                                       bool
	Features                                                       json.RawMessage
	IsConsole                                                      bool
	IsManaged                                                      *bool
}

// The legacy Network application emits integer device states. Transitions
// (adopting, upgrading, etc.) don't establish that the device is online.
type deviceState string

func (d *deviceState) UnmarshalJSON(raw []byte) error {
	var value string
	switch string(raw) {
	case "1":
		value = "1"
	case "0":
		value = "0"
	default:
		_ = json.Unmarshal(raw, &value)
	}
	*d = deviceState(value)
	return nil
}

func (d cloudDevice) managementAddress() string {
	var selected netip.Addr
	for _, raw := range []string{d.IP, d.IPAddress} {
		addr, err := netip.ParseAddr(strings.TrimSpace(raw))
		if err != nil || !addr.Is4() || !addr.IsPrivate() {
			continue
		}
		if selected.IsValid() && selected != addr {
			return ""
		}
		selected = addr
	}
	if !selected.IsValid() {
		return ""
	}
	return selected.String()
}

func compactModel(model string) string {
	return strings.Map(func(r rune) rune {
		if r == '-' || r == '_' || r == ' ' {
			return -1
		}
		return unicode.ToUpper(r)
	}, model)
}

func switchModel(model string) bool {
	m := compactModel(model)
	for _, prefix := range []string{"USW", "UNIFISWITCH", "SWITCH", "ECS", "ENTERPRISECAMPUS", "USXG", "USL2", "USFLEX", "USMINI", "USAGG", "USPRO", "USE8", "ESW"} {
		if strings.HasPrefix(m, prefix) {
			return true
		}
	}
	// Older UniFi Switch SKUs include US-8-60W, US-16-XG and US-48.
	return len(m) > 2 && m[:2] == "US" && m[2] >= '0' && m[2] <= '9'
}

// Hardware and explicit roles take precedence over switching capability.
// An in-wall AP or Dream Machine can also advertise switch ports.
func (d cloudDevice) kind() string {
	if (d.Adopted != nil && !*d.Adopted) || (d.IsManaged != nil && !*d.IsManaged) || (d.ProductLine != "" && !strings.EqualFold(d.ProductLine, "network")) {
		return ""
	}
	var features []string
	_ = json.Unmarshal(d.Features, &features)
	tags := append([]string{d.Type}, features...)
	has := func(values ...string) bool {
		for _, tag := range tags {
			if slices.Contains(values, compactModel(tag)) {
				return true
			}
		}
		return false
	}
	gateway, ap := has("GATEWAY", "UGW", "UDM", "UXG", "ROUTING"), has("UAP", "AP", "ACCESSPOINT", "RADIOS", "WIRELESS")
	for _, m := range []string{d.Model, d.Shortname} {
		sku := compactModel(m)
		gateway = gateway || singleSiteAppliance(sku) || strings.HasPrefix(sku, "USG") || strings.HasPrefix(sku, "UXG")
		for _, prefix := range []string{"UAP", "U6", "U7", "E7", "UNIFIAP", "UNIFIACCESSPOINT", "ACPRO", "ACLR", "ACLITE", "NANOHD", "FLEXHD", "UKULTRA"} {
			ap = ap || strings.HasPrefix(sku, prefix)
		}
	}
	switch {
	case gateway:
		return "gateway"
	case d.IsConsole:
		return ""
	case ap:
		return "ap"
	case has("SWITCHING", "USW", "SWITCH") || switchModel(d.Shortname) || switchModel(d.Model):
		return "switch"
	}
	return ""
}

func (d cloudDevice) isSwitch() bool { return d.kind() == "switch" }

func labelText(s string) string {
	if len(s) > 256 || strings.IndexFunc(s, unicode.IsControl) >= 0 {
		return ""
	}
	return strings.TrimSpace(s)
}

func switchMAC(input string) string {
	mac := strings.ToUpper(strings.NewReplacer(":", "", "-", "", ".", "").Replace(input))
	if len(mac) != 12 || mac == "000000000000" || mac == "FFFFFFFFFFFF" {
		return ""
	}
	if _, err := hex.DecodeString(mac); err != nil {
		return ""
	}
	return mac
}

type cloudSwitch struct {
	Kind            string `json:"kind,omitempty"`
	Host            string `json:"host"`
	Console         string `json:"console"`
	Site            string `json:"site,omitempty"`
	ID              string `json:"id"`
	MAC             string `json:"mac,omitempty"`
	Name            string `json:"name"`
	Model           string `json:"model"`
	Address         string `json:"address,omitempty"`
	Status          string `json:"status"`
	Version         string `json:"version,omitempty"`
	databaseID, ref string
	ambiguous       bool
}

func (c *consoleCatalog) addDevices(host, label, db, ref string, devices []cloudDevice) error {
	for _, d := range devices {
		kind := d.kind()
		if kind == "" {
			continue
		}
		mac := switchMAC(first(d.Mac, d.MacAddress, d.ID))
		id := first(mac, d.ID, d.LegacyID)
		if !identifier(id) {
			continue
		}
		model := first(labelText(d.Model), labelText(d.Shortname), map[string]string{"gateway": "UniFi Gateway", "ap": "UniFi AP", "switch": "UniFi Switch"}[kind])
		s := cloudSwitch{Kind: kind, Host: host, Console: first(labelText(label), host), ID: id, MAC: mac, Name: first(labelText(d.Name), model), Model: model, Status: "unknown", Version: labelText(first(string(d.Version), string(d.FirmwareVersion))),
			databaseID: first(d.SiteID, d.LegacySite, db), ref: first(d.InternalReference, ref)}
		switch strings.ToLower(first(string(d.Status), string(d.State))) {
		case "online", "connected":
			s.Status = "online"
		case "offline", "disconnected":
			s.Status = "offline"
		}
		if d.Disabled {
			s.Status = "offline"
		} else {
			s.Address = d.managementAddress()
		}
		if len(c.devices) >= maxSwitches {
			return errDirectory
		}
		c.devices = append(c.devices, s)
	}
	return nil
}

// Only the Network console itself can identify a standalone gateway.
// Managed switches, access points and router names cannot establish a site.
func gatewayDevice(devices []cloudDevice) (cloudDevice, bool) {
	var gateway cloudDevice
	for _, d := range devices {
		if !d.IsConsole || !strings.EqualFold(d.ProductLine, "network") || d.IsManaged == nil || !*d.IsManaged {
			continue
		}
		if gateway.IsConsole || !singleSiteAppliance(first(d.Shortname, d.Model)) {
			return cloudDevice{}, false
		}
		gateway = d
	}
	return gateway, gateway.IsConsole
}

func (a *account) managerDevices(ctx context.Context, key string) (consoleCatalog, error) {
	var result consoleCatalog
	result.deviceNames = make(map[string]string)
	result.gateways = make(map[string]bool)
	groups := 0
	get := func(ctx context.Context, endpoint string) ([]byte, error) { return a.managerRead(ctx, key, endpoint) }
	err := pages(ctx, managedDevices, get, func(body []byte) error {
		var page struct{ Data []json.RawMessage }
		if json.Unmarshal(body, &page) != nil || page.Data == nil || groups+len(page.Data) > maxSites {
			return errManager
		}
		groups += len(page.Data)
		for _, entry := range page.Data {
			if string(entry) == "null" {
				continue
			}
			var group struct {
				HostID, SiteID, InternalReference string
				HostName                          optionalText
				Devices                           optionalRows[cloudDevice]
			}
			if json.Unmarshal(entry, &group) != nil || !identifier(group.HostID) {
				result.skipped++
				continue
			}
			gateway, standalone := gatewayDevice(group.Devices)
			host := group.HostID
			result.deviceNames[host] = first(result.deviceNames[host], labelText(string(group.HostName)), labelText(gateway.Name))
			if standalone && (group.InternalReference == "" || group.InternalReference == "default") {
				result.gateways[host] = true
			}
			if err := result.addDevices(group.HostID, string(group.HostName), group.SiteID, group.InternalReference, group.Devices); err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		return consoleCatalog{}, err
	}
	return result, nil
}

// /devices is grouped by console, not necessarily by Network site. Only
// associate a device with a site when the correspondence is unambiguous.
func (d cloudSwitch) match(rows []site) string {
	var found string
	for _, s := range rows {
		if d.databaseID != "" && d.databaseID != s.databaseID {
			continue
		}
		if d.ref != "" && d.ref != s.Reference {
			continue
		}
		if found != "" {
			return ""
		}
		found = s.ID
	}
	return found
}

func (a *account) switches(sites []site) ([]cloudSwitch, bool) {
	byHost := map[string][]site{}
	for _, row := range sites {
		byHost[row.Host] = append(byHost[row.Host], row)
	}
	// Site Manager can provide the database id missing from an equivalent
	// SD-WAN row. Keep this alias local to the inventory join.
	type identity struct{ host, id string }
	aliases := map[identity]string{}
	for _, rows := range [][]site{a.managed, a.consoles} {
		for _, s := range rows {
			if s.databaseID != "" {
				aliases[identity{s.Host, s.ID}] = s.databaseID
			}
		}
	}
	for _, rows := range byHost {
		for i := range rows {
			if rows[i].databaseID == "" {
				rows[i].databaseID = aliases[identity{rows[i].Host, rows[i].ID}]
			}
		}
	}
	seen := map[identity]int{}
	out := []cloudSwitch{}
	truncated := false
	add := func(devices []cloudSwitch) {
		for _, d := range devices {
			if !d.ambiguous {
				d.Site = d.match(byHost[d.Host])
			}
			k := identity{d.Host, d.ID}
			if idx, ok := seen[k]; ok {
				prior := &out[idx]
				if prior.ambiguous {
					continue
				}
				if (prior.Kind != "" && d.Kind != "" && prior.Kind != d.Kind) || (prior.Site != "" && d.Site != "" && prior.Site != d.Site) ||
					(prior.Address != "" && d.Address != "" && prior.Address != d.Address) {
					prior.Site, prior.Address, prior.ambiguous = "", "", true
					continue
				}
				prior.Site = first(prior.Site, d.Site)
				prior.Address = first(prior.Address, d.Address)
				prior.Version = first(prior.Version, d.Version)
				if prior.Status == "unknown" {
					prior.Status = d.Status
				}
				continue
			}
			if len(out) >= maxSwitches {
				truncated = true
				continue
			}
			seen[k] = len(out)
			out = append(out, d)
		}
	}
	for _, scope := range a.scopes {
		if scope != nil {
			add(scope.devices)
		}
	}
	add(a.consoleSwitches)
	add(a.vpnSwitches)
	// An integrated console can be the only hardware in the account record.
	// It carries no management address unless the device inventory supplies one.
	gateways := map[string]bool{}
	for _, d := range out {
		if d.Kind == "gateway" {
			gateways[d.Host] = true
		}
	}
	for _, s := range a.consoles {
		if s.gatewayModel == "" || gateways[s.Host] || len(byHost[s.Host]) != 1 || byHost[s.Host][0].Reference != "default" {
			continue
		}
		gateways[s.Host] = true
		add([]cloudSwitch{{Host: s.Host, Console: first(labelText(s.Name), s.Host), ID: "console-gateway", Name: first(labelText(s.Name), s.Host), Kind: "gateway", Model: s.gatewayModel, Status: "unknown", ref: "default"}})
	}
	slices.SortFunc(out, func(a, b cloudSwitch) int {
		if n := strings.Compare(a.Console, b.Console); n != 0 {
			return n
		}
		if n := strings.Compare(a.Name, b.Name); n != 0 {
			return n
		}
		if n := strings.Compare(a.Host, b.Host); n != 0 {
			return n
		}
		return strings.Compare(a.ID, b.ID)
	})
	return out, truncated
}
