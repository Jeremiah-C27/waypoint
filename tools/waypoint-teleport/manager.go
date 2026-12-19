package main

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/url"
	"slices"
	"strings"
	"unicode"
)

const managerURL = "https://api.ui.com/v1"
const managedSites = managerURL + "/sites?pageSize=100"
const managedHosts = managerURL + "/hosts?pageSize=100"

var (
	errLink     = errors.New("site_link")
	errKey      = errors.New("manager_key")
	errManager  = errors.New("manager")
	errNoSites  = errors.New("no_sites")
	errLANs     = errors.New("no_lans")
	errNotFound = errors.New("not_found")
)

// A pasted Network link is a pair of identifiers, never an HTTP destination.
// Ignore the page below the selected site, its query and its fragment.
func linkSites(input string) ([]site, error) {
	var rows []site
	if len(input) > 49152 {
		return nil, errLink
	}
	for line := range strings.SplitSeq(input, "\n") {
		line = strings.TrimSpace(line)
		if line == "" {
			continue
		}
		label, link, ok := strings.Cut(line, "|")
		if !ok {
			link, label = line, ""
		}
		label = strings.TrimSpace(label)
		u, err := url.Parse(strings.TrimSpace(link))
		if err != nil || u.Scheme != "https" || !strings.EqualFold(u.Host, "unifi.ui.com") || u.User != nil ||
			u.Opaque != "" || len(label) > 128 || strings.IndexFunc(label, unicode.IsControl) >= 0 || len(rows) >= 128 {
			return nil, errLink
		}
		parts := strings.Split(strings.TrimPrefix(u.EscapedPath(), "/"), "/")
		if len(parts) < 4 || (parts[0] != "consoles" && parts[0] != "network-servers") || parts[2] != "network" {
			return nil, errLink
		}
		host, err := url.PathUnescape(parts[1])
		if err != nil || !identifier(host) || !reference(parts[3]) {
			return nil, errLink
		}
		if label == "" && parts[3] != "default" {
			label = parts[3]
		}
		row := newSite(strings.Clone(host), strings.Clone(parts[3]), strings.Clone(label))
		row.NetworkServer = parts[0] == "network-servers"
		row.Source = "link"
		rows = append(rows, row)
	}
	if len(rows) == 0 {
		return nil, errLink
	}
	return combine(rows, nil)
}

func keyOK(key string) bool {
	return len(key) > 0 && len(key) <= 4096 && strings.IndexFunc(key, func(r rune) bool { return r < 33 || r > 126 }) < 0
}

// This is a separate read-only service. Use the cookie-free client and
// never include the interactive login's cookie or cloud signature here.
func (a *account) managerRead(ctx context.Context, key, endpoint string) ([]byte, error) {
	if !keyOK(key) {
		return nil, errKey
	}
	if !strings.HasPrefix(endpoint, managerURL+"/") {
		return nil, errInvalid
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
	if err != nil {
		return nil, errManager
	}
	req.Header.Set("Accept", "application/json")
	req.Header.Set("X-API-Key", key)
	resp, err := a.api.Do(req)
	if err != nil {
		return nil, errManager
	}
	defer resp.Body.Close()
	switch resp.StatusCode {
	case 401, 403:
		return nil, errKey
	case 404:
		return nil, errNotFound
	case 429:
		return nil, errLimit
	case 200:
	default:
		return nil, errManager
	}
	const max = 16 << 20
	body, err := io.ReadAll(io.LimitReader(resp.Body, max+1))
	if err != nil || len(body) > max {
		clear(body)
		return nil, errManager
	}
	return body, nil
}

type managerSite struct {
	SiteID, HostID, InternalReference, SiteName string
	Meta                                        siteMetadata
}

// The service documents meta as version-dependent. Preserve a stable
// database identity when a server omits or changes its display fields.
type siteMetadata struct{ Name, Desc string }

func (m *siteMetadata) UnmarshalJSON(raw []byte) error {
	var v struct{ Name, Desc optionalText }
	if len(raw) > 0 && raw[0] == '{' && json.Unmarshal(raw, &v) == nil {
		m.Name, m.Desc = string(v.Name), string(v.Desc)
	}
	return nil
}

func (a *account) managerSites(ctx context.Context, key string) (consoleCatalog, error) {
	get := func(ctx context.Context, endpoint string) ([]byte, error) { return a.managerRead(ctx, key, endpoint) }
	var sites []managerSite
	var skipped int
	err := pages(ctx, managedSites, get, func(body []byte) error {
		var p struct{ Data []json.RawMessage }
		if json.Unmarshal(body, &p) != nil || p.Data == nil || len(sites)+skipped+len(p.Data) > maxSites {
			return errManager
		}
		for _, row := range p.Data {
			if string(row) == "null" {
				continue
			}
			var site managerSite
			if json.Unmarshal(row, &site) != nil || !identifier(site.HostID) ||
				(site.SiteID != "" && !identifier(site.SiteID)) ||
				(site.SiteID == "" && !reference(first(site.InternalReference, site.Meta.Name))) {
				skipped++
				continue
			}
			sites = append(sites, site)
		}
		return nil
	})
	if err != nil {
		return consoleCatalog{}, err
	}
	names := map[string]string{}
	var catalog consoleCatalog
	// Some roles can see Network sites but lack console detail access.
	// Never lose the completed list because optional metadata failed.
	err = pages(ctx, managedHosts, get, func(body []byte) error {
		hosts, err := consoleRows(body)
		if err != nil || len(names)+len(hosts) > maxSites {
			return errManager
		}
		for _, h := range hosts {
			names[h.identity()] = h.label()
			if err := catalog.collect(h, "manager"); err != nil {
				return err
			}
		}
		return nil
	})
	if err != nil {
		names = nil
		catalog = consoleCatalog{}
	}
	rows := make([]site, 0, len(sites))
	for _, s := range sites {
		ref := first(s.InternalReference, s.Meta.Name)
		row := newSite(s.HostID, ref, siteLabel(names[s.HostID], first(s.Meta.Desc, s.SiteName, ref)))
		row.databaseID, row.Source = s.SiteID, "manager"
		if !reference(ref) {
			row.Reference, row.Source = "", "unresolved"
			row.ID = targetID(s.HostID, "database:"+s.SiteID)
		}
		rows = append(rows, row)
	}
	// A host can describe additional Network sites on the same console.
	// Drop only placeholders, preserving both explicit site references.
	complete, mergeErr := mergeDirectory(nil, catalog.sites, rows, nil)
	if mergeErr != nil {
		complete, mergeErr = combine(nil, rows)
		if mergeErr != nil {
			return consoleCatalog{}, mergeErr
		}
		catalog.devices = nil
	}
	catalog.sites, catalog.skipped = complete, skipped
	if err == errLimit {
		return catalog, err
	}
	return catalog, nil
}

// Keep the three inputs independent. A resolved cloud row must never
// survive a change of scope as if the cloud had supplied its reference.
func inventory(automatic, managed, links []site) ([]site, error) {
	extra, err := combine(managed, links)
	if err != nil {
		return nil, err
	}
	result, err := combine(automatic, extra)
	if err != nil || len(links) == 0 {
		return result, err
	}
	// User labels are presentation only. Keep the original directory
	// record, permissions and routes for an exact host and site match.
	bookmarks := map[string]site{}
	for _, l := range links {
		bookmarks[l.ID] = l
	}
	for i, s := range result {
		if l, ok := bookmarks[s.ID]; ok && l.Host == s.Host && l.Reference == s.Reference {
			result[i].NetworkServer = l.NetworkServer
			if l.Name != l.Host && l.Name != l.Reference {
				result[i].Name = l.Name
			}
		}
	}
	sortSites(result)
	return result, nil
}

func (a *account) compose(scopes [maxScopes]*managerScope, links []site) ([]site, error) {
	var managed []site
	for _, entry := range scopes {
		if entry == nil {
			continue
		}
		var err error
		managed, err = combine(managed, entry.sites)
		if err != nil {
			return nil, err
		}
	}
	rows, err := mergeDirectory(a.automatic, a.consoles, managed, a.visibleLinks(links))
	if err == nil {
		for slot, old := range a.scopes {
			if old != nil && old != scopes[slot] {
				clear(old.key)
			}
		}
		a.scopes, a.managed, a.links = scopes, managed, links
	}
	return rows, err
}

func (a *account) add(ctx context.Context, cmd command) ([]site, error) {
	if !a.signedIn() {
		return nil, errSession
	}
	if cmd.Slot < 0 || cmd.Slot >= maxScopes {
		return nil, errInvalid
	}
	scopes := a.scopes
	if cmd.Op == "removelink" {
		if cmd.Key != "" || cmd.Links != "" || cmd.Remember || cmd.Slot != 0 {
			return nil, errInvalid
		}
		return a.removeLink(cmd.ID)
	}
	if cmd.Op == "clearlinks" {
		if cmd.Key != "" || cmd.Links != "" || cmd.Remember {
			return nil, errInvalid
		}
		if err := a.writeLinks(a.subject, nil); err != nil {
			return nil, err
		}
		a.savedLinks = nil
		a.linkIssue = false
		return a.compose(scopes, nil)
	}
	if cmd.Op == "forget" {
		if cmd.Key != "" || cmd.Links != "" {
			return nil, errInvalid
		}
		scopes[cmd.Slot] = nil
		return a.compose(scopes, a.links)
	}
	if (cmd.Key == "") == (cmd.Links == "") {
		return nil, errInvalid
	}
	if cmd.Key != "" {
		for slot, entry := range scopes {
			if entry != nil && slot != cmd.Slot && slices.Equal(entry.key, []byte(cmd.Key)) {
				return nil, errDuplicateKey
			}
		}
		entry, err := a.readScope(ctx, cmd.Key, cmd.Slot)
		if err != nil {
			return nil, err
		}
		scopes[cmd.Slot] = entry
		rows, err := a.compose(scopes, a.links)
		if err != nil {
			clear(entry.key)
		}
		return rows, err
	}
	rows, err := linkSites(cmd.Links)
	if err != nil {
		return nil, err
	}
	if len(a.visibleLinks(rows)) != len(rows) {
		return nil, errBlockedLink
	}
	// Pasting a corrected URL should not erase the existing local label.
	for i, r := range rows {
		if r.Name != r.Host && r.Name != r.Reference {
			continue
		}
		for _, old := range a.links {
			if old.Host == r.Host && old.Reference == r.Reference {
				rows[i].Name = old.Name
				break
			}
		}
		if rows[i].Name == r.Host {
			for _, s := range a.consoles {
				if s.Host == r.Host && s.CanMatch && s.Name != s.Host && len(s.Name) <= 128 && r.Reference == "default" {
					rows[i].Name = s.Name
					break
				}
			}
		}
	}
	links, err := combine(rows, a.links)
	if err != nil {
		return nil, err
	}
	if cmd.Remember {
		saved, err := combine(rows, a.savedLinks)
		if err != nil || a.linkIssue {
			return nil, errBookmarks
		}
		if _, err = mergeDirectory(a.automatic, a.consoles, a.managed, a.visibleLinks(links)); err != nil {
			return nil, err
		}
		if err = a.writeLinks(a.subject, saved); err != nil {
			return nil, err
		}
		a.savedLinks = saved
	}
	return a.compose(scopes, links)
}
