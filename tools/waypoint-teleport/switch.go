// An explicit, one-time UniFi Network read for the switch already selected
// by the operator. Never infer ifIndexes or LACP health from configuration.
package main

import (
	"context"
	"errors"
	"net/netip"
	"slices"
	"strings"
	"time"
	"unicode"
)

var (
	errSwitch     = errors.New("switch_match")
	errMembership = errors.New("membership")
)

type switchSnapshot struct {
	Address string  `json:"address"`
	Name    string  `json:"name"`
	Model   string  `json:"model"`
	Groups  [][]int `json:"groups"`
}

type switchIdentity struct{ ID, IPAddress, MACAddress, Name, Model string }
type switchDetail struct {
	switchIdentity
	Features struct {
		Switching *struct {
			Lags []struct {
				ID       string
				PortIdxs []int
			}
		}
	}
	Interfaces struct{ Ports []struct{ Idx int } }
}

func (device *switchDetail) snapshot(found switchIdentity) (*switchSnapshot, error) {
	if device.ID != found.ID || device.IPAddress != found.IPAddress || found.MACAddress == "" ||
		!strings.EqualFold(device.MACAddress, found.MACAddress) {
		return nil, errSwitch
	}
	for _, label := range []string{device.Name, device.Model} {
		if len(label) > 256 || strings.IndexFunc(label, unicode.IsControl) >= 0 {
			return nil, errMembership
		}
	}
	feature := device.Features.Switching
	if feature == nil || feature.Lags == nil || len(feature.Lags) > 512 {
		return nil, errMembership
	}
	known := make(map[int]bool)
	for _, port := range device.Interfaces.Ports {
		known[port.Idx] = true
	}
	snapshot := &switchSnapshot{Address: found.IPAddress, Name: device.Name, Model: device.Model, Groups: [][]int{}}
	used := make(map[int]bool)
	ids := make(map[string]bool)
	for _, lag := range feature.Lags {
		if !reference(lag.ID) || ids[lag.ID] || len(lag.PortIdxs) == 0 || len(lag.PortIdxs) > 512 {
			return nil, errMembership
		}
		ids[lag.ID] = true
		for _, p := range lag.PortIdxs {
			if p < 1 || p > 65535 || !known[p] || used[p] {
				return nil, errMembership
			}
			used[p] = true
		}
		slices.Sort(lag.PortIdxs)
		snapshot.Groups = append(snapshot.Groups, lag.PortIdxs)
	}
	slices.SortFunc(snapshot.Groups, func(a, b []int) int { return a[0] - b[0] })
	return snapshot, nil
}

func (a *account) switchGroups(ctx context.Context, cmd command) (*switchSnapshot, error) {
	if a.active || a.pending != nil {
		return nil, errBusy
	}
	ip, err := netip.ParseAddr(cmd.Address)
	if err != nil || !ip.Is4() || !ip.IsPrivate() {
		return nil, errSwitch
	}
	sites, err := linkSites(cmd.Links)
	if err != nil || len(sites) != 1 {
		return nil, errLink
	}
	ctx, cancel := context.WithTimeout(ctx, 45*time.Second)
	defer cancel()
	c, err := a.connector(ctx, cmd.Key, sites[0])
	if err != nil {
		return nil, err
	}
	devices, err := listNetwork[switchIdentity](ctx, c, "/devices", "ipAddress.eq('"+ip.String()+"')", 2)
	if err != nil {
		return nil, err
	}
	if len(devices) != 1 || devices[0].IPAddress != ip.String() || !reference(devices[0].ID) {
		return nil, errSwitch
	}
	var detail switchDetail
	if err = c.read(ctx, "/devices/"+devices[0].ID, &detail); err != nil {
		return nil, err
	}
	return detail.snapshot(devices[0])
}
