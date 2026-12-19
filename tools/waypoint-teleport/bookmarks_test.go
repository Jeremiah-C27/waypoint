package main

import (
	"context"
	"net/http"
	"os"
	"slices"
	"strings"
	"testing"
)

func TestRemoteConsoleMetadata(t *testing.T) {
	_, r := firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response {
		if req.URL.String() != accountHosts {
			t.Fatal("unexpected read")
		}
		return reply(200, `{"data":[
 {"id":"standalone:1","type":"ucore","userData":{"name":"Warehouse","sites":[{"internalReference":"default"}],"devices":[{"model":"USW-48","mac":"001122334455"}]}},
 {"id":"standalone:2","type":"ucore","reportedState":"{\"name\":\"Workshop\",\"hardware\":{\"shortname\":\"UCG-Ultra\"}}"},
 {"id":"invited:3","hardware":{"shortname":"UDM-SE"},"userData":{"hostname":"Shop"}},
 {"id":"shared","type":"network-server","userData":{"model":"UDM"}},
 {"id":"blocked","isBlocked":true,"userData":{"sites":[{"name":"default"}]}}
 ]}`)
	})
	if len(r.Sites) != 5 || r.Inventory.Blocked != 1 || len(r.Inventory.Switches) != 3 || len(switchRows(r.Inventory.Switches)) != 1 || switchRows(r.Inventory.Switches)[0].Site != "standalone:1" {
		t.Fatal(r.Sites, r.Inventory)
	}
	for _, s := range r.Sites {
		if s.Host == "primary" {
			continue
		}
		if s.Host == "shared" {
			if s.CanMatch || s.Reference != "" {
				t.Fatal("inferred site on shared host")
			}
			continue
		}
		if s.Name == s.Host || s.Source != "account" || s.Online || s.Reference != "default" || len(s.Routes) != 0 {
			t.Fatal(s)
		}
	}
}

func TestRemoteConsoleLinksRememberOnlyConfirmedTargets(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("APPDATA", dir)
	t.Setenv("XDG_CONFIG_HOME", dir)
	login := func() (*supervisor, response) {
		return firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response {
			if req.URL.String() != accountHosts {
				t.Fatal("unexpected read")
			}
			return reply(200, `{"data":[{"type":"ucore","id":"aaa:10"},{"type":"ucore","id":"bbb:20"},{"type":"console","id":"cccc-3333"},{"type":"protect","id":"recorder"},{"type":"access","id":"hub"}]}`)
		})
	}
	ctx := context.Background()
	s, r := login()
	if r.Inventory.Account != 3 || r.Inventory.Rows != 5 || r.Inventory.Other != 2 || len(r.Sites) != 4 {
		t.Fatal(r.Inventory)
	}
	for _, v := range r.Sites {
		if v.Host != "primary" && (!v.CanMatch || v.Reference != "" || v.Online) {
			t.Fatal("sparse console became a site", v)
		}
	}
	const base = "https://unifi.ui.com/consoles/"
	input := "East | " + base + "aaa:10/network/default/settings?private=value#secret\n" + base + "aaa:11/network/default\n" + base + "aaa:12/network/default"
	r = s.handle(ctx, command{Op: "import", Links: input, Remember: true})
	if r.Error != "" || len(r.Sites) != 6 || r.Inventory.SavedLinks != 3 {
		t.Fatal(r.Error, r.Sites)
	}
	path, err := linkPath(r.Inventory.Subject)
	if err != nil {
		t.Fatal(err)
	}
	b, err := os.ReadFile(path)
	if err != nil || strings.ContainsAny(string(b), "/?#") || strings.Contains(string(b), "private") || strings.Contains(string(b), "secret") {
		t.Fatal("unexpected stored content", err)
	}
	if other, err := readLinks(strings.Repeat("f", 64)); err != nil || len(other) != 0 {
		t.Fatal("cross-account links")
	}
	r = s.handle(ctx, command{Op: "import", Links: base + "session-only/network/default"})
	if len(r.Sites) != 7 || r.Inventory.SavedLinks != 3 {
		t.Fatal("session links leaked")
	}
	s.handle(ctx, command{Op: "logout"})
	s, r = login()
	if len(r.Sites) != 6 || r.Inventory.SavedLinks != 3 || !slices.ContainsFunc(r.Sites, func(v site) bool {
		return v.Host == "aaa:10" && v.Name == "East" && v.Source == "link" && !v.Online && len(v.Routes) == 0
	}) {
		t.Fatal("incorrect restoration", r.Sites)
	}
	r = s.handle(ctx, command{Op: "clearlinks"})
	if r.Error != "" || len(r.Sites) != 4 || r.Inventory.SavedLinks != 0 {
		t.Fatal("clear failed", r.Sites)
	}
	if _, err = os.Stat(path); !os.IsNotExist(err) {
		t.Fatal("saved file retained")
	}
	if err = os.WriteFile(path, []byte(`[{"Host":"invalid/path","Reference":"default"}]`), 0600); err != nil {
		t.Fatal(err)
	}
	_, r = login()
	if !r.Inventory.LinkIssue || len(r.Sites) != 4 {
		t.Fatal("invalid bookmarks affected real sites")
	}
}

func TestUnknownRemoteHostAndBlockedBookmarks(t *testing.T) {
	host := strings.Repeat("A", 60) + ":1234567"
	s, r := firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response {
		return reply(200, `[{"id":"`+host+`","type":"unrecognized"},{"id":"hidden","isBlocked":true}]`)
	})
	if r.Inventory.Account != 1 || !slices.ContainsFunc(r.Sites, func(row site) bool { return row.Host == host && row.CanMatch && row.Reference == "" && !row.Online }) {
		t.Fatal(r.Sites)
	}
	link := "https://unifi.ui.com/consoles/hidden/network/default"
	r = s.handle(context.Background(), command{Op: "import", Links: link})
	if r.Error != "blocked_link" {
		t.Fatal("blocked console admitted")
	}
	links, _ := linkSites(link)
	restored, err := s.account.compose(s.account.scopes, links)
	if err != nil || len(restored) != 2 {
		t.Fatal("saved link admitted", restored)
	}
}

func TestRemoveOneLink(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("APPDATA", dir)
	t.Setenv("XDG_CONFIG_HOME", dir)
	login := func() (*supervisor, response) {
		return firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response {
			if req.URL.String() != accountHosts {
				t.Fatal("unexpected read")
			}
			return reply(200, `{"data":[{"type":"ucore","id":"remote"}]}`)
		})
	}
	ctx := context.Background()
	s, _ := login()
	send := func(c command) response { return s.handle(ctx, c) }
	const base = "https://unifi.ui.com/consoles/"
	r := send(command{Op: "import", Remember: true, Links: "Branch | " + base + "shared/network/east\nBranch | " + base + "shared/network/west\n" + base + "primary/network/default\n" + base + "remote/network/default"})
	if r.Error != "" || len(r.Inventory.Links) != 4 || r.Inventory.SavedLinks != 4 || len(r.Sites) != 4 {
		t.Fatal("setup", r)
	}
	r = send(command{Op: "import", Links: base + "temp/network/default"})
	if len(r.Inventory.Links) != 5 {
		t.Fatal(r.Error)
	}
	remove := func(id string) response { return send(command{Op: "removelink", ID: id}) }
	if r = remove("bogus"); r.Error != "link_changed" || len(r.Inventory.Links) != 5 {
		t.Fatal("unknown link removed")
	}
	if r = remove("temp"); r.Error != "" || len(r.Inventory.Links) != 4 || r.Inventory.SavedLinks != 4 {
		t.Fatal("session removal")
	}
	if r = remove(targetID("shared", "west")); r.Error != "" || len(r.Sites) != 3 || r.Inventory.SavedLinks != 3 || !slices.ContainsFunc(r.Sites, func(v site) bool { return v.Host == "shared" && v.Reference == "east" }) {
		t.Fatal("wrong sibling", r.Sites)
	}
	if r = remove("primary"); r.Error != "" || len(r.Sites) != 3 || r.Inventory.SavedLinks != 2 || !slices.ContainsFunc(r.Sites, func(v site) bool { return v.Host == "primary" && v.Online && v.MissingNetworks }) {
		t.Fatal("lost VPN row", r.Sites)
	}
	if r = remove("remote"); r.Error != "" || len(r.Sites) != 3 || r.Inventory.SavedLinks != 1 || !slices.ContainsFunc(r.Sites, func(v site) bool { return v.Host == "remote" && v.Source == "unresolved" }) {
		t.Fatal("missing placeholder", r.Sites)
	}
	send(command{Op: "logout"})
	s, r = login()
	if len(r.Inventory.Links) != 1 || !r.Inventory.Links[0].Saved || r.Inventory.Links[0].Reference != "east" {
		t.Fatal("removed links returned", r.Sites)
	}
	path, _ := linkPath(r.Inventory.Subject)
	saved, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(path, []byte("broken"), 0600); err != nil {
		t.Fatal(err)
	}
	if r = remove(targetID("shared", "east")); r.Error != "bookmarks" || len(r.Inventory.Links) != 1 || len(r.Sites) != 3 {
		t.Fatal("disk failure changed session")
	}
	if err = os.WriteFile(path, saved, 0600); err != nil {
		t.Fatal(err)
	}
	if r = remove(targetID("shared", "east")); r.Error != "" || len(r.Inventory.Links) != 0 || r.Inventory.SavedLinks != 0 {
		t.Fatal("last link retained")
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatal("file retained")
	}
}

func TestSparseHostResolutionWithNetworkDevices(t *testing.T) {
	const gw = `{"name":"Office","productLine":"network","model":"UCG Max","isManaged":true,"isConsole":true}`
	s, r := firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case accountHosts:
			return reply(200, `{"data":[{"id":"one","type":"ucore"},{"id":"two","type":"ucore","devices":[`+gw+`]}]}`)
		case managedSites:
			return reply(200, `{"data":[{"hostId":"primary","siteId":"site-1","meta":{"name":"default"}}]}`)
		case managedHosts:
			return reply(200, `{"data":[{"id":"one","type":"ucore"},{"id":"shared","type":"network-server"},{"id":"blocked","isBlocked":true}]}`)
		case managedDevices:
			return reply(200, `{"data":[{"hostId":"one","hostName":"North","devices":[`+gw+`]},{"hostId":"shared","devices":[`+gw+`]},{"hostId":"blocked","devices":[`+gw+`]},{"hostId":"three","devices":[`+gw+`]},{"hostId":"ap","devices":[{"model":"UCG","isConsole":false,"isManaged":true,"productLine":"network"}]}]}`)
		case managedIdentity:
			return reply(404, "")
		}
		t.Fatal("unexpected call")
		return nil
	})
	if len(r.Sites) != 3 || !slices.ContainsFunc(r.Sites, func(v site) bool {
		return v.Host == "two" && v.Reference == "default" && v.Name == "Office" && !v.Online
	}) {
		t.Fatal("embedded console not recovered", r.Sites)
	}
	r = s.handle(context.Background(), command{Op: "import", Key: "example"})
	if r.Error != "" || len(r.Sites) != 5 {
		t.Fatal(r.Error, r.Sites)
	}
	for _, v := range r.Sites {
		if v.Host == "shared" {
			if v.Reference != "" {
				t.Fatal("guessed shared site")
			}
			continue
		}
		if v.Host == "primary" {
			continue
		}
		if v.Reference != "default" || v.Online || len(v.Routes) != 0 || v.Name == v.Host || (v.Host == "one" && v.Name != "North") {
			t.Fatal(v)
		}
	}
}

func TestDesktopBookmarkStoreNeverFallsBackToPlaintext(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("APPDATA", dir)
	t.Setenv("XDG_CONFIG_HOME", dir)
	subject := strings.Repeat("b", 64)
	var stored []bookmark
	a := account{bookmarkStore: func(op, id string, rows []bookmark) ([]bookmark, error) {
		if id != subject {
			t.Fatal("wrong account")
		}
		switch op {
		case "save":
			stored = rows
		case "load":
			return stored, nil
		default:
			t.Fatal("wrong operation")
		}
		return nil, nil
	}}
	siteRows, err := linkSites("Office | https://unifi.ui.com/consoles/testhost/network/default")
	if err != nil || a.writeLinks(subject, siteRows) != nil {
		t.Fatal("save")
	}
	if got, err := a.readLinks(subject); err != nil || len(got) != 1 || got[0].Name != "Office" {
		t.Fatal("load", err, got)
	}
	a.bookmarkStore = func(string, string, []bookmark) ([]bookmark, error) { return nil, errBookmarks }
	if a.writeLinks(subject, siteRows) == nil || a.writeLinks(subject, nil) == nil {
		t.Fatal("failed desktop storage must block saves and deletion")
	}
	path, _ := linkPath(subject)
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatal("unexpected plaintext file")
	}
}
