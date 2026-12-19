package main

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"testing"
)

func remoteSession(t *testing.T, remote responder) (*supervisor, response) {
	t.Helper()
	dir := t.TempDir()
	t.Setenv("XDG_CONFIG_HOME", dir)
	t.Setenv("APPDATA", dir)
	a := newAccount(responder(func(r *http.Request) *http.Response {
		switch r.URL.String() {
		case loginURL:
			return signedIn()
		case accessURL:
			return reply(200, loginFixture)
		case hostsURL:
			return reply(200, singleEmptyVPN)
		case accountHosts:
			return reply(200, `{"data":[{"id":"gw1"},{"id":"gw2"},{"id":"gw3"},{"id":"gw4"},{"id":"gw5"}]}`)
		}
		if r.Method != "GET" || r.URL.Host != "cloudaccess.svc.ui.com" || r.URL.Path != "/devices" || r.URL.Query().Get("type") != "ucore" || r.URL.Query().Get("withUserData") != "true" || r.Header.Get("Cookie") != "" || r.Header.Get("X-API-Key") != "" || !strings.HasPrefix(r.Header.Get("Authorization"), "AWS4-") {
			t.Fatal("unexpected remote directory request")
		}
		return remote(r)
	}))
	t.Cleanup(a.close)
	s := &supervisor{account: a}
	return s, s.handle(context.Background(), command{Op: "login", User: "fixture", Password: "example"})
}

func TestAccountRemoteDirectoryAndLocalDelete(t *testing.T) {
	reads := 0
	s, r := remoteSession(t, func(req *http.Request) *http.Response {
		reads++
		at, _ := strconv.Atoi(req.URL.Query().Get("nextToken"))
		rows := []any{}
		for i := at; i < at+5; i++ {
			id := fmt.Sprintf("gw%d", i)
			if i == 0 {
				id = "primary"
			}
			rows = append(rows, map[string]any{"deviceId": id, "type": "ucore", "state": map[string]any{"reported": map[string]any{"name": fmt.Sprintf("Location %d", i), "hardware": map[string]any{"shortname": "UCG-Ultra"}}}, "devices": []any{map[string]string{"id": fmt.Sprintf("%012x", 1234+i), "model": "USW-Pro-48"}}})
		}
		p := map[string]any{"devices": rows}
		if at < 20 {
			p["nextToken"] = strconv.Itoa(at + 5)
		}
		b, _ := json.Marshal(p)
		return reply(200, string(b))
	})
	if r.Error != "" || r.Inventory.RemoteRows != 25 || r.Inventory.Pages != 5 || len(r.Sites) != 25 || len(r.Inventory.Switches) != 50 || len(switchRows(r.Inventory.Switches)) != 25 || reads != 5 {
		t.Fatalf("wrong counts %+v %d", r.Inventory, len(r.Sites))
	}
	for _, site := range r.Sites {
		if site.Reference != "default" || site.Online != (site.Host == "primary") || len(site.Routes) != 0 || site.CanMatch || site.Name == site.Host {
			t.Fatal("incorrect target", site)
		}
	}
	run := func(c command) response { return s.handle(context.Background(), c) }
	const link = "https://unifi.ui.com/consoles/"
	if r = run(command{Op: "import", Remember: true, Links: link + "gw1/network/default\n" + link + "manual/network/default"}); r.Error != "" || r.Inventory.SavedLinks != 2 {
		t.Fatal(r)
	}
	if r = run(command{Op: "deletesite", ID: "gw1"}); r.Error != "" || len(r.Sites) != 25 || len(r.Inventory.Switches) != 48 || len(switchRows(r.Inventory.Switches)) != 24 || r.Inventory.SavedLinks != 1 {
		t.Fatal("site or switch left behind", r)
	}
	if r = run(command{Op: "deletesite", ID: "primary"}); r.Error != "" || len(r.Sites) != 24 || r.Inventory.VPN != 0 {
		t.Fatal("vpn delete", r)
	}
	if r = run(command{Op: "deletesite", ID: "manual"}); r.Error != "" || len(r.Sites) != 23 || r.Inventory.SavedLinks != 0 || reads != 5 {
		t.Fatal("manual delete", r)
	}
	if rows, err := readLinks(s.account.subject); err != nil || len(rows) != 0 {
		t.Fatal("saved links remain")
	}
	if r = run(command{Op: "connect", ID: "gw1"}); r.Error != "changed" {
		t.Fatal("deleted site selectable", r)
	}
	if r = run(command{Op: "reload"}); r.Error != "" || len(r.Sites) != 25 || reads != 10 || len(r.Inventory.Switches) != 50 || len(switchRows(r.Inventory.Switches)) != 25 || slices.ContainsFunc(r.Sites, func(v site) bool { return v.Host == "manual" }) {
		t.Fatal("resync", r)
	}
}

func TestRemoteFailureAndSiblings(t *testing.T) {
	denied := false
	s, r := remoteSession(t, func(req *http.Request) *http.Response {
		if denied {
			return reply(403, "")
		}
		return reply(200, `{"data":{"devices":[{"deviceId":"gw1","isBlocked":true},{"deviceId":"gw2","type":"network-server","sites":[{"internalReference":"east","devices":[{"id":"aabbcc001122","model":"USW-Pro-48"}]},{"internalReference":"west","devices":[{"id":"aabbcc001133","model":"USW-Pro-48"}]}]}]}}`)
	})
	if r.Error != "" || len(r.Sites) != 6 || len(r.Inventory.Switches) != 2 {
		t.Fatal(r)
	}
	r = s.handle(context.Background(), command{Op: "deletesite", ID: targetID("gw2", "west")})
	if r.Error != "" || len(r.Sites) != 5 || len(r.Inventory.Switches) != 1 || r.Inventory.Switches[0].Site != targetID("gw2", "east") {
		t.Fatal("wrong sibling", r)
	}
	denied = true
	r = s.handle(context.Background(), command{Op: "reload"})
	if r.Error != "" || len(r.Sites) != 6 || r.Inventory.Issue != "denied" || len(r.Inventory.Switches) != 0 {
		t.Fatal("remote failure erased independent directories or retained stale switches", r)
	}
}

// An account can report many separate consoles but only a single VPN site.
// Exercise the same login, link, deletion and reload operations as the UI.
func TestStandaloneAccountDirectory(t *testing.T) {
	host := func(i int) string { return fmt.Sprintf("%060X:%d", i+1, 100000000+i) }
	var links []string
	var devices []any
	for i := 0; i < 40; i++ {
		row := map[string]any{"deviceId": host(i), "type": "ucore", "userData": map[string]any{"controllers": []string{"network", "protect"}}}
		if i%2 == 1 {
			row["sites"] = []any{map[string]any{"siteId": "db-only", "devices": []any{map[string]string{"id": fmt.Sprintf("%012x", i+20), "model": "USW-Pro-48"}}}}
		}
		if i == 2 {
			row["deviceName"] = "North"
		}
		if i == 3 {
			row["state"] = map[string]any{"reported": map[string]any{"consoleName": "South"}}
		}
		devices = append(devices, row)
		links = append(links, "https://unifi.ui.com/consoles/"+host(i)+"/network/default")
	}
	b, _ := json.Marshal(map[string]any{"devices": devices})
	s, r := remoteSession(t, func(*http.Request) *http.Response { return reply(200, string(b)) })
	run := func(c command) response {
		t.Helper()
		v := s.handle(context.Background(), c)
		if v.Error != "" {
			t.Fatal(v.Error)
		}
		return v
	}
	if len(r.Sites) != 46 {
		t.Fatal("missing records", len(r.Sites), r.Error)
	}
	for _, v := range r.Sites {
		if !consoleAddress(v.Host) {
			continue
		}
		if !v.CanMatch || v.Reference != "" || v.Online {
			t.Fatal("expected standalone suggestion", v)
		}
		if (v.Host == host(2) && v.Name != "North") || (v.Host == host(3) && v.Name != "South") {
			t.Fatal("lost name", v)
		}
	}
	r = run(command{Op: "import", Remember: true, Links: strings.Join(links, "\n")})
	if len(r.Sites) != 46 || r.Inventory.SavedLinks != 40 {
		t.Fatal("duplicate or missing site", len(r.Sites))
	}
	run(command{Op: "import", Remember: true, Links: "Depot | " + links[1]})
	r = run(command{Op: "reload"})
	if len(r.Sites) != 46 || !slices.ContainsFunc(r.Sites, func(v site) bool {
		return v.ID == host(1) && v.Name == "Depot" && v.Source == "link" && !v.Online && len(v.Routes) == 0
	}) {
		t.Fatal("missing renamed link")
	}
	if len(r.Inventory.Switches) != 20 || !slices.ContainsFunc(r.Inventory.Switches, func(d cloudSwitch) bool { return d.Host == host(1) && d.Site == host(1) }) {
		t.Fatal("lost switch association")
	}
	r = run(command{Op: "deletesite", ID: host(1)})
	if len(r.Sites) != 45 || r.Inventory.SavedLinks != 39 || len(r.Inventory.Switches) != 19 {
		t.Fatal("delete left stale data")
	}
	r = run(command{Op: "reload"})
	if len(r.Sites) != 46 || !slices.ContainsFunc(r.Sites, func(v site) bool { return v.Host == host(1) && v.CanMatch && v.Name != "Depot" }) {
		t.Fatal("resync didn't restore just the original suggestion")
	}
}

func TestRemoteStandaloneExceptions(t *testing.T) {
	body := `{"devices":[
	{"deviceId":"gw1","type":"network-server","sites":[{"siteId":"db"}]},
	{"deviceId":"gw2","sites":[{"siteId":"east"},{"siteId":"west"}]},
	{"deviceId":"gw3","sites":[{"internalReference":"bad/path"}]},
	{"deviceId":"gw4","sites":[{"siteReference":"branch"}],"consoleName":"Hub"},
	{"deviceId":"recorder","controllers":["protect"]},
	{"deviceId":"gw5","shadow":{"state":{"reported":{"deviceName":"North","controllers":["network","protect"]}}}}
	]}`
	_, r := remoteSession(t, func(*http.Request) *http.Response { return reply(200, body) })
	if len(r.Sites) != 7 {
		t.Fatal(r.Sites)
	}
	for _, v := range r.Sites {
		switch v.Host {
		case "primary":
		case "gw4":
			if v.Reference != "branch" || v.CanMatch || !strings.Contains(v.Name, "Hub") {
				t.Fatal(v)
			}
		case "gw5":
			if !v.CanMatch || v.Name != "North" {
				t.Fatal(v)
			}
		default:
			if v.CanMatch || v.Reference != "" || v.Host == "recorder" {
				t.Fatal("unsafe default", v)
			}
		}
	}
}
