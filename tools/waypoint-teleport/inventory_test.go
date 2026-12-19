package main

import (
	"context"
	"encoding/json"
	"net/http"
	"slices"
	"strings"
	"testing"
)

const consolePage = `{"data":[
  {"id":"gw:1","reportedState":{"name":"Original","controllers":[{"name":"network"}]}},
  {"id":"gw:2","reportedState":{"name":"North","hardware":{"shortname":"UDMPRO"},"controllers":[{"name":"network","sites":[{"id":"db2","name":"default","desc":"Default","devices":[{"mac":"AABBCC112201","name":"Core","model":"USW Pro 48 PoE","ip":"10.55.0.2","status":"online","version":"7.0"}]}]}]}},
  {"id":"cam:1","reportedState":{"name":"Recorder","controllers":[{"name":"protect"}]}}
 ],"nextToken":"ab+/&"}`
const moreConsoles = `{"data":[
  {"id":"shared:3","hostName":"Warehouse","sites":[{"siteId":"db3","internalReference":"west","meta":{"desc":"West"}},{"siteId":"db4","internalReference":"east","meta":{"desc":"East"}}]},
  {"id":"gw:4","reportedState":{"name":"North","hardware":{"shortname":"UCGMAX"},"controllers":[{"name":"network"}]}}
 ]}`

func TestSignInListsAccountNetworkConsolesAndSwitches(t *testing.T) {
	pages := 0
	a := newAccount(responder(func(r *http.Request) *http.Response {
		switch r.URL.String() {
		case loginURL:
			return signedIn()
		case accessURL:
			return reply(200, `{"identityId":"fixture-id","accessKeyId":"fixture-access","secretKey":"fixture-private","sessionToken":"fixture-token"}`)
		case remoteConsoles:
			return reply(200, `{"devices":[]}`)
		case hostsURL:
			return reply(200, `{"data":[{"hostId":"gw:1","hostName":"Original","connectionState":"CONNECTED","sites":[{"networks":[{"subnet":"10.204.44.1/24","routingAllowed":true,"routerIp":"10.204.44.1"}]}]}]}`)
		}
		if r.URL.Host != "cloudaccess.svc.ui.com" || r.URL.Path != "/api/v1/hosts" || r.Method != "GET" || !strings.HasPrefix(r.Header.Get("Authorization"), "AWS4-") || r.Header.Get("Cookie") != "" || r.Header.Get("X-API-Key") != "" {
			t.Fatalf("unexpected console request %s", r.URL.Path)
		}
		pages++
		switch r.URL.Query().Get("nextToken") {
		case "":
			return reply(200, consolePage)
		case "ab+/&":
			return reply(200, moreConsoles)
		}
		t.Fatal("bad continuation")
		return nil
	}))
	s := supervisor{account: a}
	r := s.handle(context.Background(), command{Op: "login", User: "test@example.org", Password: "test-only"})
	if r.State != "sites" || r.Error != "" || len(r.Sites) != 5 || pages != 2 {
		t.Fatalf("one VPN site plus four additional sites expected, got %d from %d supplemental pages, error %s", len(r.Sites), pages, r.Error)
	}
	targets := map[string]bool{}
	for _, row := range r.Sites {
		targets[row.Host+"/"+row.Reference] = true
		if row.Host == "gw:1" {
			if !row.Online || !slices.Equal(row.Routes, []string{"10.204.44.0/24"}) || row.Source != "" {
				t.Fatal("lost live gateway")
			}
		} else if row.Online || len(row.Routes) != 0 || !row.imported() {
			t.Fatal("invented Teleport availability")
		}
	}
	for _, id := range []string{"gw:1/default", "gw:2/default", "shared:3/east", "shared:3/west", "gw:4/default"} {
		if !targets[id] {
			t.Fatalf("missing %s", id)
		}
	}
	b, _ := json.Marshal(r)
	if !strings.Contains(string(b), "USW Pro 48 PoE") || strings.Contains(string(b), "fixture-") || strings.Contains(string(b), "Recorder") {
		t.Fatal("switch absent or unrelated data visible")
	}
}

func TestOptionalRecordsCannotHideOtherAccountSites(t *testing.T) {
	rows, err := consoleRows([]byte(`{"data":{"hosts":[
		{"id":"one","userData":{"controllers":["network"]},"reportedState":{"devices":{"total":6},"hardware":{"shortname":"UDM"}}},
		{"id":"two","sites":[{"name":"default","devices":[{"model":{"name":"new"}},{"model":"USW-24","id":"aabbcc001122"}]}]},
		{"id":"three","model":"UDR","userData":{"apps":{"enabled":["network"]}}},
		{"id":"four","controllers":[{"name":"protect"}]}
	]}}`))
	if err != nil {
		t.Fatal(err)
	}
	var catalog consoleCatalog
	for _, row := range rows {
		if err := catalog.collect(row, "account"); err != nil {
			t.Fatal(err)
		}
	}
	if len(catalog.sites) != 3 || len(catalog.devices) != 1 || catalog.devices[0].MAC != "AABBCC001122" {
		t.Fatalf("optional metadata lost the remaining sites or switches %+v", catalog)
	}
}

func TestTwoInventoryScopesDoNotInventLiveVPNRows(t *testing.T) {
	a := newAccount(nil)
	defer a.close()
	missing := newSite("shared", "", "Warehouse")
	missing.ID, missing.Source, missing.databaseID = targetID("shared", "database:db"), "unresolved", "db"
	real := newSite("shared", "west", "Warehouse")
	real.Source, real.databaseID = "manager", "db"
	var scopes [maxScopes]*managerScope
	scopes[0] = &managerScope{sites: []site{missing}}
	scopes[1] = &managerScope{sites: []site{real}}
	rows, err := a.compose(scopes, nil)
	if err != nil || len(rows) != 1 || rows[0].Source != "manager" || rows[0].Reference != "west" || rows[0].Online {
		t.Fatal("an imported site became a VPN row", rows, err)
	}
}

func TestExpiredSignInRemovesVisibleSwitchesAndKeys(t *testing.T) {
	s := inventorySession(t, func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case managedSites:
			return reply(200, `{"data":[null,{"hostId":"a","siteId":"db","meta":{"name":"default"}}]}`)
		case managedDevices:
			return reply(200, `{"data":[null,{"hostId":"a","devices":[{"id":"1234567890ab","model":"USW Pro 48"}]}]}`)
		default:
			return reply(404, "")
		}
	})
	r := s.handle(context.Background(), command{Op: "import", Key: "demo-key"})
	if r.Error != "" || len(r.Inventory.Switches) != 1 || len(r.Sites) != 2 {
		t.Fatal("nullable entries suppressed good rows", r.Error)
	}
	key := s.account.scopes[0].key
	u, _ := http.NewRequest("GET", loginURL, nil)
	s.account.auth.Jar.SetCookies(u.URL, []*http.Cookie{{Name: "UBIC_AUTH", Value: "", Domain: ".ui.com", Path: "/", MaxAge: -1}})
	r = s.handle(context.Background(), command{Op: "reload"})
	if r.State != "signed_out" || r.Inventory != nil || len(r.Sites) != 0 || s.account.active || !slices.Equal(key, make([]byte, len(key))) {
		t.Fatal("retained data after login expired", r.State)
	}
}

func TestSharedConsoleCanSupplySitesMissingFromManagerPage(t *testing.T) {
	ctx := context.Background()
	limited := false
	s := inventorySession(t, func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case managedSites:
			return reply(200, `{"data":[{"hostId":"shared","siteId":"west-db","meta":{"name":"west","desc":"West"}},null]}`)
		case managedHosts:
			if limited {
				return reply(429, "")
			}
			return reply(200, `{"data":[{"id":"shared","reportedState":{"name":"Office","controllers":[{"name":"network","sites":[{"siteId":"west-db","internalReference":"west"},{"siteId":"east-db","internalReference":"east","devices":[{"type":"usw","mac":"00:11:22:33:44:55","ip":"10.2.3.4"}]}]}]}}]}`)
		case managedDevices, managedIdentity:
			if limited {
				t.Fatalf("continued after limit at %s", req.URL.Path)
			}
			return reply(200, `{"data":[]}`)
		}
		t.Fatal("unexpected request")
		return nil
	})
	r := s.handle(ctx, command{Op: "import", Key: "demo-key"})
	if r.Error != "" || len(r.Sites) != 3 || r.Inventory.Managed != 2 || len(r.Inventory.Switches) != 1 || r.Inventory.Switches[0].Site != targetID("shared", "east") {
		t.Fatal("missing embedded site or switch", r.Sites, r.Error)
	}
	limited = true
	r = s.handle(ctx, command{Op: "reload"})
	if r.Error != "" || len(r.Sites) != 2 || len(r.Inventory.Switches) != 0 || r.Inventory.Scopes[0].DeviceIssue != "limited" {
		t.Fatal("lost good sites or retained stale data", r)
	}
}

func TestSameConsoleDefaultAndAnotherSiteDoNotCollapse(t *testing.T) {
	s := inventorySession(t, func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case managedSites:
			return reply(200, `{"data":[{"hostId":"shared","siteId":"a","meta":{"name":"default"}},{"hostId":"shared","siteId":"b","meta":{"name":"other"}}]}`)
		case managedHosts:
			return reply(200, `{"data":[{"id":"shared","model":"UDR","reportedState":{"name":"HQ"}}]}`)
		case managedDevices:
			return reply(200, `{"data":[{"hostId":"shared","devices":[{"id":"aa1122334455","model":"USW-24","siteId":"b"}]}]}`)
		case managedIdentity:
			return reply(404, "")
		}
		t.Fatal("unexpected request")
		return nil
	})
	r := s.handle(context.Background(), command{Op: "import", Key: "demo-key"})
	if len(r.Sites) != 3 || len(r.Inventory.Switches) != 1 || r.Inventory.Switches[0].Site != targetID("shared", "other") {
		t.Fatal("default site swallowed its sibling", r)
	}
}
