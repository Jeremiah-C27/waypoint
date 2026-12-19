package main

import (
	"context"
	"encoding/json"
	"net/http"
	"slices"
	"strings"
	"testing"
)

const loginFixture = `{"identityId":"user-fixture","accessKeyId":"read-fixture","secretKey":"secret-fixture","sessionToken":"temporary-fixture"}`

func inventorySession(t *testing.T, extra responder) *supervisor {
	t.Helper()
	a := newAccount(responder(func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case loginURL:
			return signedIn()
		case accessURL:
			return reply(200, loginFixture)
		case remoteConsoles:
			return reply(200, `{"devices":[]}`)
		case hostsURL:
			return reply(200, `{"data":[{"hostId":"original","hostName":"HQ","connectionState":"CONNECTED"}]}`)
		case accountHosts:
			return reply(403, `{"error":"private-fixture"}`)
		}
		if req.URL.Scheme != "https" || req.URL.Host != "api.ui.com" || req.Header.Get("Cookie") != "" || req.Header.Get("Authorization") != "" || req.Method != "GET" || req.Header.Get("X-API-Key") == "" {
			t.Fatalf("unexpected request to %s", req.URL.Path)
		}
		return extra(req)
	}))
	s := &supervisor{account: a}
	r := s.handle(context.Background(), command{Op: "login", User: "test", Password: "example"})
	if r.Error != "" || len(r.Sites) != 1 || r.Inventory.AccountIssue != "denied" || r.Inventory.VPN != 1 || len(r.Inventory.Subject) != 64 {
		t.Fatalf("partial directory %+v", r)
	}
	return s
}

func TestSwitchInventoryIsScopedPagedAndCleared(t *testing.T) {
	ctx := context.Background()
	denied := false
	failedPage := false
	reads := 0
	s := inventorySession(t, func(req *http.Request) *http.Response {
		reads++
		k := req.Header.Get("X-API-Key")
		if k == "bad" || (denied && k == "second-fixture") {
			return reply(403, `{}`)
		}
		host := "gw:1"
		if k == "second-fixture" {
			host = "gw:2"
		}
		switch req.URL.Path {
		case "/v1/whoami":
			return reply(200, `{"data":{"key":{"id":"private-fixture","type":"ORG"},"principal":{"orgId":"private-fixture"}}}`)
		case "/v1/sites":
			return reply(200, `{"data":[{"hostId":"`+host+`","siteId":"x","meta":{"name":"default","desc":"Office"}}]}`)
		case "/v1/hosts":
			return reply(200, `{"data":[]}`)
		case "/v1/devices":
			if req.URL.Query().Get("pageSize") != "100" {
				t.Fatal("invalid page size")
			}
			if token := req.URL.Query().Get("nextToken"); token != "" {
				if token != "aa+/=&" {
					t.Fatal("bad token")
				}
				if failedPage {
					return reply(403, "")
				}
				return reply(200, `{"data":[{"hostId":"`+host+`","hostName":"Office","devices":[
                    {"name":"Core","model":"USW","id":"001122334455","ip":"10.1.1.2","note":"private-fixture"},
                    {"model":"US-8-60W","id":"0022AA33BB44","ip":"198.51.100.25","status":"offline"},
                    {"model":"U7 Pro","name":"Switch","id":"00aabbcc0d11"},
                    {"model":"UDM PRO","name":"Switch","id":"00aabbcc0d12","isConsole":true},
                    {"model":"USW","id":"00aabbcc0d13","isManaged":false}]}]}`)
			}
			return reply(200, `{"data":[{"hostId":"`+host+`","hostName":"Office","devices":[
                {"name":"Core","shortname":"USWPRO48POE","mac":"00:11:22:33:44:55","ip":"10.1.1.2","version":"7.1","status":"online","productLine":"network"}]}],"nextToken":"aa+/=&"}`)
		}
		t.Fatalf("unexpected endpoint %s", req.URL.Path)
		return nil
	})
	r := s.handle(ctx, command{Op: "import", Key: "first-fixture"})
	if r.Error != "" || len(r.Sites) != 2 || len(r.Inventory.Switches) != 4 || len(r.Inventory.Scopes) != 1 || r.Inventory.Scopes[0].Kind != "organization" {
		t.Fatalf("initial inventory %+v", r)
	}
	if len(switchRows(r.Inventory.Switches)) != 2 {
		t.Fatal("incorrect switch count")
	}
	for _, d := range r.Inventory.Switches {
		if d.Site != "gw:1" || (d.Status == "online" && d.Address != "10.1.1.2") || (d.Status == "offline" && d.Address != "") {
			t.Fatalf("bad binding %+v", d)
		}
	}
	firstReads := reads
	if r = s.handle(ctx, command{Op: "import", Slot: 1, Key: "first-fixture"}); r.Error != "duplicate_key" || reads != firstReads {
		t.Fatal("duplicated key")
	}
	if r = s.handle(ctx, command{Op: "import", Slot: maxScopes, Key: "out-of-range"}); r.Error != "invalid" || reads != firstReads {
		t.Fatal("oversized slot")
	}
	r = s.handle(ctx, command{Op: "import", Slot: 1, Key: "second-fixture"})
	if r.Error != "" || len(r.Sites) != 3 || len(r.Inventory.Switches) != 8 || len(r.Inventory.Scopes) != 2 {
		t.Fatalf("lost second Fabric or reused IP, %+v", r.Inventory)
	}
	data, _ := json.Marshal(r)
	if strings.Contains(string(data), "-fixture") {
		t.Fatal("key, user or API error body in response")
	}
	r = s.handle(ctx, command{Op: "import", Slot: 1, Key: "bad"})
	if r.Error != "manager_key" || len(r.Inventory.Switches) != 8 {
		t.Fatal("failed replacement changed active set")
	}
	prior := s.account.scopes[1].key
	denied = true
	r = s.handle(ctx, command{Op: "reload"})
	if r.Error != "manager_key" || len(r.Sites) != 2 || len(r.Inventory.Switches) != 4 || r.Inventory.Switches[0].Host != "gw:1" || !slices.Equal(prior, make([]byte, len(prior))) {
		t.Fatal("revoked data survived")
	}
	failedPage = true
	r = s.handle(ctx, command{Op: "reload"})
	if r.Error != "" || len(r.Sites) != 2 || len(r.Inventory.Switches) != 0 || r.Inventory.Scopes[0].DeviceIssue != "denied" {
		t.Fatalf("published partial results or lost good sites, %+v", r.Inventory)
	}
	failedPage = false
	r = s.handle(ctx, command{Op: "reload"})
	if r.Error != "" || len(r.Inventory.Switches) != 4 {
		t.Fatal("recovery")
	}
	before := reads
	key := s.account.scopes[0].key
	r = s.handle(ctx, command{Op: "forget", Slot: 0})
	if r.Error != "" || len(r.Sites) != 1 || len(r.Inventory.Switches) != 0 || len(r.Inventory.Scopes) != 0 || !slices.Equal(key, make([]byte, len(key))) || reads != before {
		t.Fatal("forget failed")
	}
	if r = s.handle(ctx, command{Op: "logout"}); r.Inventory != nil || s.account.subject != "" || s.account.consoleSwitches != nil {
		t.Fatal("account data persisted")
	}
}

func TestNetworkDevicesAreClassifiedByHardwareAndBoundToTheCorrectSite(t *testing.T) {
	for _, model := range []string{"USW-Pro-48-PoE", "USWPRO48POE", "UniFi Switch Flex", "US-16-XG", "US48P500", "USW-Flex-Mini", "ECS-48-PoE", "Switch Pro Max 24 PoE"} {
		if !(cloudDevice{Model: model}).isSwitch() {
			t.Error("missed", model)
		}
	}
	for _, model := range []string{"USG", "USG-PRO-4", "U6-SwitchRoom", "UCG MAX", "Dream Machine", "AI Pro", "UXG Lite", "UAP-AC-PRO", "UNVR", "G5 Bullet"} {
		if (cloudDevice{Model: model, Name: "USW Pro"}).isSwitch() {
			t.Error("wrongly listed", model)
		}
	}
	a, b := newSite("one", "east", "Office"), newSite("one", "west", "Office")
	a.databaseID, b.databaseID = "a", "b"
	rows := []site{a, b}
	if (cloudSwitch{}).match(rows) != "" || (cloudSwitch{databaseID: "b"}).match(rows) != b.ID || (cloudSwitch{ref: "east"}).match(rows) != a.ID || (cloudSwitch{ref: "east", databaseID: "b"}).match(rows) != "" {
		t.Fatal("ambiguous device assigned to a site")
	}
	acc := account{}
	d := cloudSwitch{Host: "one", ID: "X", ref: "west", Address: "192.168.1.1"}
	acc.consoleSwitches = []cloudSwitch{d}
	d.ref = "east"
	acc.vpnSwitches = []cloudSwitch{d}
	found, _ := acc.switches(rows)
	if len(found) != 1 || found[0].Site != "" || found[0].Address != "" {
		t.Fatal("conflicting device records risk targeting the wrong switch")
	}
}

func TestCloudRefreshSeparatesSourcesAndNeverMixesIdentities(t *testing.T) {
	ctx := context.Background()
	stale, changed := false, false
	s := supervisor{account: newAccount(responder(func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case loginURL:
			return signedIn()
		case accessURL:
			if changed {
				return reply(200, strings.Replace(loginFixture, "user-fixture", "other-fixture", 1))
			}
			return reply(200, loginFixture)
		case remoteConsoles:
			return reply(200, `{"devices":[]}`)
		case hostsURL:
			return reply(503, "")
		case accountHosts:
			if stale {
				return reply(429, "")
			}
			return reply(200, `[{"id":"host:1","userData":{"controllers":["network"]},"reportedState":{"name":"Hub","hardware":{"shortname":"UDMSE"}}},{"id":"host:2","userData":{"apps":["network"]}},{"id":"host:3","isBlocked":true,"model":"UDR"}]`)
		}
		t.Fatal("unexpected endpoint")
		return nil
	}))}
	r := s.handle(ctx, command{Op: "login", User: "test", Password: "example"})
	if r.Error != "" || r.Inventory.VPNIssue != "unavailable" || len(r.Sites) != 2 || r.Inventory.Account != 2 {
		t.Fatal("dropped independent directory", r)
	}
	for _, v := range r.Sites {
		if v.Online || v.Host == "host:2" && v.Source != "unresolved" {
			t.Fatal("guessed online status or network reference")
		}
	}
	stale = true
	r = s.handle(ctx, command{Op: "reload"})
	if r.Inventory.AccountIssue != "limited" || len(r.Sites) > 0 {
		t.Fatal("stale console directory")
	}
	changed = true
	r = s.handle(ctx, command{Op: "reload"})
	if r.State != "signed_out" || r.Error != "expired" || r.Inventory != nil || s.account.subject != "" {
		t.Fatal("identity changed during session")
	}
}

func switchRows(rows []cloudSwitch) []cloudSwitch {
	return slices.DeleteFunc(slices.Clone(rows), func(d cloudSwitch) bool { return d.Kind != "switch" })
}
func TestDeviceRolesTakePrecedenceOverSwitching(t *testing.T) {
	for _, tc := range []struct{ model, deviceType, want string }{
		{"UDM-SE", "", "gateway"}, {"Dream Machine Pro Max", "", "gateway"}, {"UDM Pro", "udm", "gateway"},
		{"U7 Pro Max", "", "ap"}, {"U6-IW", "uap", "ap"}, {"E7 Campus", "", "ap"}, {"Unknown", "uap", "ap"},
		{"USW Pro Max 48 PoE", "usw", "switch"}, {"US-8-60W", "", "switch"},
	} {
		d := cloudDevice{Model: tc.model, Type: tc.deviceType, Features: []byte(`["switching"]`)}
		if d.kind() != tc.want {
			t.Error(tc, d.kind())
		}
	}
}
