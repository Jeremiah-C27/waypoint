package main

import (
	"context"
	"io"
	"slices"
	"strings"
	"time"
)

// Do not pass raw Network configuration to the UI. Suggestions never become
// advertised routes or change the gateway's Teleport permissions.
type consoleResult struct {
	Devices     []cloudSwitch `json:"devices,omitempty"`
	DeviceState string        `json:"device_state,omitempty"`
	Subject     string        `json:"subject"`
	ID          string        `json:"id"`
	Status      string        `json:"status"`
	Subnets     []string      `json:"subnets"`
}

type networkConfig struct {
	Meta struct{ RC string } `json:"meta"`
	Data []struct {
		Name     string `json:"name"`
		Site     string `json:"site_id"`
		Purpose  string `json:"purpose"`
		Enabled  *bool  `json:"enabled"`
		Subnet   string `json:"ip_subnet"`
		VlanOnly bool   `json:"vlan_only"`
	} `json:"data"`
}

func (config *networkConfig) privateLANs(target site) ([]string, error) {
	if config.Meta.RC != "ok" || config.Data == nil || len(config.Data) > 512 {
		return nil, errProtocol
	}
	var rows []inventoryLAN
	for _, n := range config.Data {
		if n.Site != "" && target.databaseID != "" && n.Site != target.databaseID {
			return nil, errChanged
		}
		if (n.Enabled != nil && !*n.Enabled) || n.VlanOnly || strings.EqualFold(strings.TrimSpace(n.Name), "teleport") {
			continue
		}
		switch n.Purpose {
		case "corporate", "guest", "lan":
			rows = appendLAN(rows, "", n.Subnet, 0)
		}
	}
	result := []string{}
	for _, n := range rows {
		if n.Subnet != "" && !strings.HasSuffix(n.Subnet, "/31") && !strings.HasSuffix(n.Subnet, "/32") {
			result = append(result, n.Subnet)
		}
	}
	return result, nil
}

func (s *supervisor) accountTarget(id string, devicesOnly bool) (site, bool) {
	a := s.account
	for _, t := range s.sites {
		if t.ID != id || t.ID != targetID(t.Host, t.Reference) || !identifier(t.Host) || !reference(t.Reference) ||
			a.blocked[t.Host] || (!devicesOnly && (t.AccountNetworks || len(t.Routes) != 0 || t.CanLoadLANs)) {
			continue
		}
		if t.Source != "account" && t.Source != "link" && !(t.vpnRecord && t.Online && (devicesOnly || t.MissingNetworks)) {
			continue
		}
		for _, known := range a.consoles {
			if known.Host != t.Host {
				continue
			}
			if known.Reference == t.Reference && known.Source == "account" &&
				(known.databaseID == "" || t.databaseID == "" || known.databaseID == t.databaseID) {
				if t.databaseID == "" {
					t.databaseID = known.databaseID
				}
				return t, true
			}
			// A confirmed Network link can resolve a sparse directory entry.
			if t.Source == "link" && known.Reference == "" && slices.ContainsFunc(a.links, func(l site) bool {
				return l.Host == t.Host && l.Reference == t.Reference
			}) {
				return t, true
			}
		}
	}
	return site{}, false
}

func (s *supervisor) consoleInventory(ctx context.Context, id string, devicesOnly bool) consoleResult {
	result := consoleResult{Subject: s.account.subject, ID: id, Status: "unmatched", Subnets: []string{}}
	if devicesOnly {
		result.Status = "devices"
		result.DeviceState = "unmatched"
	}
	target, ok := s.accountTarget(id, devicesOnly)
	if !ok || s.worker != nil || result.Subject == "" {
		return result
	}
	ctx, cancel := context.WithTimeout(ctx, 14*time.Second)
	defer cancel()
	a := s.account
	g, err := a.credentials(ctx)
	if devicesOnly {
		result.DeviceState = "unavailable"
		if err == nil {
			result.Devices, result.DeviceState = a.consoleDevices(ctx, g, target)
		} else if err == errAccess {
			result.DeviceState = "denied"
		}
		return result
	}
	var config networkConfig
	var status int
	if err == nil {
		err = a.withConsole(ctx, g, func(stream io.ReadWriter) error {
			var requestErr error
			status, requestErr = consoleExchange(stream, g.identity, target, nil, &config)
			return requestErr
		})
	}
	switch {
	case ctx.Err() != nil:
		result.Status = "timeout"
	case err == errAccess || status == 401 || status == 403:
		result.Status = "denied"
	case err == errLimit || status == 429:
		result.Status = "limited"
	case err == errProtocol:
		result.Status = "format"
	case err != nil:
		result.Status = "unavailable"
	case status == 404 || status == 405:
		result.Status = "unsupported"
	case status != 200:
		result.Status = "unavailable"
	default:
		rows, e := config.privateLANs(target)
		switch {
		case e == errChanged:
			result.Status = "mismatch"
		case e != nil:
			result.Status = "format"
		case len(rows) == 0:
			result.Status = "empty"
		default:
			result.Status = "read"
			result.Subnets = rows
		}
	}
	if result.Status == "read" || result.Status == "empty" {
		result.Devices, result.DeviceState = a.consoleDevices(ctx, g, target)
	}
	return result
}

type deviceList struct {
	basic bool
	Meta  struct{ RC string } `json:"meta"`
	Data  []cloudDevice       `json:"data"`
}

// The basic listing often omits IP addresses. Prefer the detailed read
// and retain a partial list on consoles that only implement the basic one.
func (a *account) consoleDevices(ctx context.Context, g grant, t site) ([]cloudSwitch, string) {
	ctx, cancel := context.WithTimeout(ctx, 8*time.Second)
	defer cancel()
	for _, basic := range []bool{false, true} {
		reply := deviceList{basic: basic}
		var code int
		err := a.withConsole(ctx, g, func(stream io.ReadWriter) error {
			var e error
			code, e = consoleExchange(stream, g.identity, t, nil, &reply)
			return e
		})
		if code == 401 || code == 403 || err == errAccess {
			return nil, "denied"
		}
		if code == 429 {
			return nil, "limited"
		}
		if ctx.Err() != nil {
			return nil, "timeout"
		}
		if !basic && (code == 404 || code == 405 || err == errProtocol || err == errSignaling) {
			continue
		}
		if err != nil || code != 200 {
			return nil, "unavailable"
		}
		return reply.inventory(t)
	}
	return nil, "unavailable"
}

func (reply *deviceList) inventory(t site) ([]cloudSwitch, string) {
	if reply.Meta.RC != "ok" || reply.Data == nil || len(reply.Data) > maxSwitches {
		return nil, "unavailable"
	}
	siteID := t.databaseID
	for i := range reply.Data {
		d := &reply.Data[i]
		switch d.State {
		case "1":
			d.State = "online"
		case "0":
			d.State = "offline"
		}
		for _, id := range []string{d.SiteID, d.LegacySite} {
			if id == "" {
				continue
			}
			if siteID != "" && id != siteID {
				return nil, "unavailable"
			}
			siteID = id
		}
	}
	var c consoleCatalog
	if c.addDevices(t.Host, t.Name, t.databaseID, t.Reference, reply.Data) != nil {
		return nil, "unavailable"
	}
	seen := map[string]bool{}
	var rows []cloudSwitch
	for _, d := range c.devices {
		if (t.databaseID != "" && d.databaseID != t.databaseID) || d.ref != t.Reference || seen[d.ID] {
			return nil, "unavailable"
		}
		d.Site = t.ID
		rows = append(rows, d)
		seen[d.ID] = true
	}
	return rows, "read"
}
