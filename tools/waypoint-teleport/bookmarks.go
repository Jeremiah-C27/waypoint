package main

import (
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"unicode"
)

// Persist only opt-in Network targets, never a pasted URL or live state.
type bookmark struct {
	Host, Reference, Label string
	NetworkServer          bool `json:",omitempty"`
}

var errBookmarks = errors.New("bookmarks")
var errBlockedLink = errors.New("blocked_link")
var errLinkChanged = errors.New("link_changed")

// A link can be hidden by a matching VPN or Site Manager row. Keep the
// deletion target independent of the merged directory and its sort order.
type linkInfoRow struct {
	ID            string `json:"id"`
	Host          string `json:"host"`
	Reference     string `json:"reference"`
	Saved         bool   `json:"saved"`
	NetworkServer bool   `json:"network_server,omitempty"`
}

func (a *account) linkRows() []linkInfoRow {
	saved := make(map[string]bool, len(a.savedLinks))
	for _, s := range a.savedLinks {
		saved[s.ID] = true
	}
	var rows []linkInfoRow
	for _, s := range a.links {
		rows = append(rows, linkInfoRow{s.ID, s.Host, s.Reference, saved[s.ID], s.NetworkServer})
	}
	return rows
}

func (a *account) removeLink(id string) ([]site, error) {
	match := func(s site) bool { return s.ID == id && s.Source == "link" }
	if !identifier(id) || !slices.ContainsFunc(a.links, match) {
		return nil, errLinkChanged
	}
	links := slices.DeleteFunc(slices.Clone(a.links), match)
	rows, err := mergeDirectory(a.automatic, a.consoles, a.managed, a.visibleLinks(links))
	if err != nil {
		return nil, err
	}
	if slices.ContainsFunc(a.savedLinks, match) {
		// Refuse to overwrite a changed or unreadable list from another instance.
		disk, err := a.readLinks(a.subject)
		if err != nil {
			return nil, errBookmarks
		}
		if !slices.EqualFunc(disk, a.savedLinks, func(x, y site) bool {
			return x.Host == y.Host && x.Reference == y.Reference && x.Name == y.Name && x.NetworkServer == y.NetworkServer
		}) {
			return nil, errLinkChanged
		}
		remaining := slices.DeleteFunc(disk, match)
		if err = a.writeLinks(a.subject, remaining); err != nil {
			return nil, err
		}
		a.savedLinks = remaining
	}
	a.links = links
	return rows, nil
}

func (a *account) visibleLinks(links []site) []site {
	if len(a.blocked) == 0 {
		return links
	}
	return slices.DeleteFunc(slices.Clone(links), func(s site) bool { return a.blocked[s.Host] })
}

func linkPath(subject string) (string, error) {
	base, err := os.UserConfigDir()
	if _, decodeErr := hex.DecodeString(subject); err != nil || len(subject) != 64 || decodeErr != nil {
		return "", errBookmarks
	}
	return filepath.Join(base, "Waypoint", "unifi-links-"+subject+".json"), nil
}

func readLinks(subject string) ([]site, error) { return (&account{}).readLinks(subject) }
func (a *account) readLinks(subject string) ([]site, error) {
	if a.bookmarkStore != nil {
		rows, err := a.bookmarkStore("load", subject, nil)
		if err != nil {
			return nil, errBookmarks
		}
		return decodeLinks(rows)
	}
	path, err := linkPath(subject)
	if err != nil {
		return nil, err
	}
	info, err := os.Lstat(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	const max = 256 << 10
	if err != nil || !info.Mode().IsRegular() || info.Size() > max {
		return nil, errBookmarks
	}
	f, err := os.Open(path)
	if err != nil {
		return nil, errBookmarks
	}
	defer f.Close()
	b, err := io.ReadAll(io.LimitReader(f, max+1))
	var saved []bookmark
	if err != nil || len(b) > max || json.Unmarshal(b, &saved) != nil || len(saved) > 128 {
		return nil, errBookmarks
	}
	return decodeLinks(saved)
}
func decodeLinks(saved []bookmark) ([]site, error) {
	if len(saved) > 128 {
		return nil, errBookmarks
	}
	var rows []site
	for _, v := range saved {
		if !identifier(v.Host) || !reference(v.Reference) || len(v.Label) > 128 || strings.IndexFunc(v.Label, unicode.IsControl) >= 0 {
			return nil, errBookmarks
		}
		row := newSite(v.Host, v.Reference, v.Label)
		row.NetworkServer = v.NetworkServer
		row.Source = "link"
		rows = append(rows, row)
	}
	return combine(rows, nil)
}

func (a *account) writeLinks(subject string, rows []site) error {
	path, err := linkPath(subject)
	if err != nil || len(rows) > 128 {
		return errBookmarks
	}
	if len(rows) == 0 && a.bookmarkStore == nil {
		if err := os.Remove(path); err != nil && !errors.Is(err, os.ErrNotExist) {
			return errBookmarks
		}
		return nil
	}
	saved := make([]bookmark, 0, len(rows))
	for _, row := range rows {
		label := row.Name
		if label == row.Host {
			label = ""
		}
		if row.Source != "link" || !identifier(row.Host) || !reference(row.Reference) || len(label) > 128 {
			return errBookmarks
		}
		saved = append(saved, bookmark{row.Host, row.Reference, label, row.NetworkServer})
	}
	if a.bookmarkStore != nil {
		_, err := a.bookmarkStore("save", subject, saved)
		return err
	}
	dir := filepath.Dir(path)
	if os.MkdirAll(dir, 0700) != nil {
		return errBookmarks
	}
	f, err := os.CreateTemp(dir, ".unifi-links-*")
	if err != nil {
		return errBookmarks
	}
	defer os.Remove(f.Name())
	err = json.NewEncoder(f).Encode(saved)
	if err == nil {
		err = f.Sync()
	}
	if f.Close() != nil || err != nil || os.Rename(f.Name(), path) != nil {
		return errBookmarks
	}
	return nil
}

// Delete the target from the session's actual directory sources. Only a
// fresh directory read can supply the cloud entry again. No blocklist is
// written. A saved link must be durably removed before changing the session.
func (s *supervisor) deleteSite(id string) error {
	a := s.account
	if !a.signedIn() {
		return errSession
	}
	if !identifier(id) {
		return errChanged
	}
	match := func(v site) bool { return v.ID == id }
	idx := slices.IndexFunc(s.sites, match)
	linked := slices.ContainsFunc(a.links, match)
	if idx < 0 && !linked {
		return errChanged
	}
	if linked {
		if _, err := a.removeLink(id); err != nil {
			return err
		}
	}
	if idx < 0 {
		return nil
	}
	target := s.sites[idx]
	others := slices.ContainsFunc(s.sites, func(v site) bool { return v.Host == target.Host && v.ID != id })
	drop := func(v site) bool {
		return v.Host == target.Host && (v.ID == id || (!others && v.consoleOnly) ||
			(target.databaseID != "" && target.databaseID == v.databaseID && v.Reference == ""))
	}
	// Resolve device ownership while all siblings are still present. Never
	// move an unassigned switch onto the last remaining sibling by elimination.
	var siblings []site
	for _, v := range s.sites {
		if v.Host == target.Host {
			siblings = append(siblings, v)
		}
	}
	dropDevice := func(d cloudSwitch) bool {
		if d.Host != target.Host {
			return false
		}
		if !others {
			return true
		}
		return d.match(siblings) == id || (target.databaseID != "" && d.databaseID == target.databaseID)
	}
	pruneDevices := func(devices []cloudSwitch) []cloudSwitch {
		for i, d := range devices {
			if d.Host == target.Host && others && d.match(siblings) == "" && d.ref == "" && d.databaseID == "" {
				devices[i].ambiguous = true
			}
		}
		return slices.DeleteFunc(devices, dropDevice)
	}
	for _, scope := range a.scopes {
		if scope == nil {
			continue
		}
		scope.sites = slices.DeleteFunc(scope.sites, drop)
		scope.devices = pruneDevices(scope.devices)
		hosts := map[string]bool{}
		for _, v := range scope.sites {
			hosts[v.Host] = true
		}
		scope.summary.Sites = len(scope.sites)
		scope.summary.Consoles = len(hosts)
		scope.summary.Switches = min(scope.summary.Switches, len(scope.devices))
	}
	a.consoleSwitches = pruneDevices(a.consoleSwitches)
	a.vpnSwitches = pruneDevices(a.vpnSwitches)
	a.automatic = slices.DeleteFunc(a.automatic, drop)
	a.consoles = slices.DeleteFunc(a.consoles, drop)
	a.managed = slices.DeleteFunc(a.managed, drop)
	s.sites = slices.DeleteFunc(s.sites, match)
	return nil
}
