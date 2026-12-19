package main

import (
	"context"
	"encoding/json"
	"net/http"
	"slices"
	"strings"
	"testing"
)

// An empty VPN network list, an empty account directory and a missing
// Site Manager key are three independent conditions.
func firstSignIn(t *testing.T, vpn string, other responder) (*supervisor, response) {
	t.Helper()
	a := newAccount(responder(func(r *http.Request) *http.Response {
		switch r.URL.String() {
		case loginURL:
			return signedIn()
		case accessURL:
			return reply(200, loginFixture)
		case remoteConsoles:
			return reply(200, `{"devices":[]}`)
		case hostsURL:
			return reply(200, vpn)
		}
		return other(r)
	}))
	s := &supervisor{account: a}
	t.Cleanup(func() { a.close() })
	r := s.handle(context.Background(), command{Op: "login", User: "test@example.org", Password: "example"})
	if r.State != "sites" || r.Error != "" {
		t.Fatal(r.State, r.Error)
	}
	return s, r
}

const singleEmptyVPN = `{"data":[{"hostId":"primary","hostName":"Head office","connectionState":"CONNECTED","sites":[{"siteId":"site-1","networks":[]}]}]}`

func TestDirectDirectoryKeepsConsolesWithVariableMetadata(t *testing.T) {
	calls := 0
	_, r := firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response {
		if req.URL.Host != "cloudaccess.svc.ui.com" || req.URL.Path != "/api/v1/hosts" || req.Method != "GET" || req.Header.Get("Cookie") != "" || req.Header.Get("X-API-Key") != "" {
			t.Fatal("unexpected request")
		}
		calls++
		switch req.URL.Query().Get("nextToken") {
		case "":
			return reply(200, `{"data":{"hosts":[
                {"id":"primary","reportedState":{"name":"HQ","hardware":{"shortname":"UDM"}}},
                {"id":"north","type":"ucore","name":"North","reportedState":null},
                {"id":"south","hostName":"South","reportedState":{"hardware":{"model":{"sku":"unknown"}},"controllers":{"network":{"sites":[{"internalReference":"branch","devices":[{"model":"USW-Pro-48-PoE","mac":"cabbcc123456","ip":"10.12.13.2"}]}]}}}},
                {"id":"archive","reportedState":{"name":"Camera archive","controllers":{"protect":{}}}},
                {"id":"not/a/segment","model":"UDR"},
                {"id":"blocked","model":"UDR","isBlocked":true}
            ],"pagination":{"nextToken":"ab+/&"}}}`)
		case "ab+/&":
			return reply(200, `{"data":{"hosts":[
                {"id":"cloud","type":"network-server","userData":{"permissions":{"network.management":["read"]}},"reportedState":{"name":"Branch office"}},
                {"id":"west","name":"West","userData":"unknown","reportedState":{"hardware":{"shortname":"UCGMAX"}}},
                {"id":"east","name":"East","controllers":{"network":{"sites":[{"internalReference":"a"},{"internalReference":"b"}]}}},
                {"id":"missing-block-flag","isBlocked":1,"model":"UDM"},
                null
            ]}}`)
		}
		t.Fatal("unexpected token")
		return nil
	})
	if calls != 2 || len(r.Sites) != 7 || r.Inventory.Account != 7 || r.Inventory.VPN != 1 || len(r.Inventory.Switches) != 3 || len(switchRows(r.Inventory.Switches)) != 1 {
		t.Fatalf("wanted 7 distinct targets and one switch across two pages, got %d sites, %d switches, %d pages", len(r.Sites), len(r.Inventory.Switches), calls)
	}
	expected := map[string]string{"primary/default": "", "north/": "unresolved", "south/branch": "account", "cloud/": "unresolved", "west/default": "account", "east/a": "account", "east/b": "account"}
	for _, s := range r.Sites {
		key := s.Host + "/" + s.Reference
		if source, ok := expected[key]; !ok || source != s.Source || s.Online != (s.Host == "primary") {
			t.Fatal("incorrect site association", key, s.Source)
		}
		delete(expected, key)
	}
	if switchRows(r.Inventory.Switches)[0].Site != targetID("south", "branch") {
		t.Fatal("wrong site for embedded switch")
	}
	data, _ := json.Marshal(r.Inventory)
	for _, item := range []string{`"account_rows":11`, `"unreadable":3`, `"blocked":1`, `"other":1`} {
		if !strings.Contains(string(data), item) {
			t.Fatal("missing source count", item)
		}
	}
	if strings.Contains(string(data), "Camera archive") || strings.Contains(string(data), "fixture") {
		t.Fatal("unrelated response fields retained")
	}
}

func TestDirectEmptyDirectoryDiffersFromUnreadableOrOtherHosts(t *testing.T) {
	for _, tc := range []struct{ data, count string }{
		{`{"data":[]}`, `"account_rows":0`},
		{`[{},null,{"id":"a/b"}]`, `"unreadable":3`},
		{`{"data":[{"id":"hidden","isBlocked":true,"model":"UDM"}]}`, `"blocked":1`},
		{`{"data":[{"id":"cam","reportedState":{"controllers":[{"name":"protect"}]}}]}`, `"other":1`},
	} {
		_, r := firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response { return reply(200, tc.data) })
		data, _ := json.Marshal(r.Inventory)
		if r.Inventory.AccountIssue != "" || len(r.Sites) != 1 || len(r.Inventory.Switches) != 0 || !strings.Contains(string(data), tc.count) {
			t.Errorf("missing count %s", tc.count)
		}
	}
}

func TestAccountPagingRejectsConflictingOrRepeatedNestedTokens(t *testing.T) {
	for _, data := range []string{
		`{"nextToken":"outer","data":{"hosts":[{"id":"gw","model":"UDM"}],"nextToken":"inner"}}`,
		`{"data":{"hosts":[{"id":"gw","model":"UDM"}],"pagination":{"nextToken":"again"}}}`,
	} {
		calls := 0
		_, r := firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response {
			calls++
			if calls > 2 {
				t.Fatal("did not stop pagination")
			}
			return reply(200, data)
		})
		if r.Inventory.AccountIssue != "unavailable" || len(r.Sites) != 1 || r.Inventory.Account != 0 {
			t.Fatal("partial or inconsistent results exposed")
		}
	}
}

func TestVPNWithoutNetworksCanReadMatchingManagerLANs(t *testing.T) {
	const api = "/v1/connector/consoles/primary/network/integration/v1/sites"
	ctx := context.Background()
	cidr := "10.123.117.0/24"
	calls := 0
	s, r := firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case accountHosts:
			return reply(200, `{"data":[]}`)
		case managedSites:
			return reply(200, `{"data":[{"hostId":"primary","siteId":"site-1","meta":{"name":"default","desc":"Office"}}]}`)
		case managedDevices, managedHosts:
			return reply(200, `{"data":[]}`)
		case managedIdentity:
			return reply(200, `{"data":{"key":{"type":"ORG"},"grants":{"hosts":{"wildcard":false,"count":1}},"reach":[{"surface":"connector","allowed":true,"applications":["network"]}]}}`)
		}
		if req.Header.Get("X-API-Key") != "test-key" || req.Header.Get("Cookie") != "" || req.Method != "GET" {
			t.Fatal("scope")
		}
		switch req.URL.Path {
		case api:
			return reply(200, `{"offset":0,"count":1,"totalCount":1,"data":[{"id":"site-local","internalReference":"default","name":"Office"}]}`)
		case api + "/site-local/devices":
			return reply(200, `{"offset":0,"count":0,"totalCount":0,"data":[]}`)
		case api + "/site-local/networks":
			return reply(200, `{"offset":0,"count":1,"totalCount":1,"data":[{"id":"staff","name":"Staff","enabled":true,"management":"GATEWAY"}]}`)
		case api + "/site-local/networks/staff":
			calls++
			address := "10.123.117.1"
			if calls > 1 {
				address = "10.123.118.1"
			}
			return reply(200, `{"id":"staff","name":"Staff","enabled":true,"management":"GATEWAY","ipv4Configuration":{"hostIpAddress":"`+address+`","prefixLength":24}}`)
		default:
			t.Fatal("unexpected request", req.URL.Path)
			return nil
		}
	})
	if len(r.Sites) != 1 || !r.Sites[0].Online || len(r.Sites[0].Routes) != 0 {
		t.Fatal("wrong initial status")
	}
	if _, err := chooseRoutes(r.Sites[0], []string{cidr}, nil); err != errChanged {
		t.Fatal("automatic row accepted an unverified route")
	}
	r = s.handle(ctx, command{Op: "import", Key: "test-key"})
	if r.Error != "" || len(r.Sites) != 1 || !r.Sites[0].Online || r.Sites[0].Source != "" || calls != 0 {
		t.Fatal("changed vpn target or unsolicited LAN read")
	}
	r = s.handle(ctx, command{Op: "networks", ID: "primary"})
	if r.Error != "" || len(r.Sites) != 1 || !r.Sites[0].Online || !slices.Equal(r.Sites[0].Routes, []string{cidr}) {
		t.Fatal("missing LAN for live row", r.Error)
	}
	if _, err := chooseRoutes(r.Sites[0], []string{"10.123.118.0/24"}, nil); err != errChanged {
		t.Fatal("accepted substituted LAN")
	}
	if _, err := s.connect(ctx, "primary", []string{cidr}); err != errChanged || calls != 2 {
		t.Fatal("did not recheck LANs before starting adapter", err, calls)
	}
	r = s.handle(ctx, command{Op: "forget", Slot: 0})
	if r.Error != "" || len(r.Sites) != 1 || !r.Sites[0].Online || len(r.Sites[0].Routes) != 0 {
		t.Fatal("scope removal kept stale networks")
	}
	if err := s.networks(ctx, "primary"); err != errChanged {
		t.Fatal("LAN source survived key removal")
	}
}

func TestVPNSupplementCannotOverrideGatewayRestrictions(t *testing.T) {
	original, err := parseSites([]byte(singleEmptyVPN), nil)
	if err != nil {
		t.Fatal(err)
	}
	primary := original[0]
	imported := newSite("primary", "default", "Head office")
	imported.Source, imported.databaseID, imported.slot = "manager", "site-1", 3
	imported.CanLoadLANs = true
	imported.Routes = []string{"10.11.12.0/24"}
	for _, change := range []string{"offline", "different-db", "unresolved", "placeholder", "disabled", "different-host", "different-site", "verified-vpn", "link", "account"} {
		v, m := primary, imported
		switch change {
		case "offline":
			v.Online = false
			v.hostConnected = false
		case "different-db":
			m.databaseID = "another"
		case "unresolved":
			m.Source = "unresolved"
			m.Reference = ""
			m.ID = targetID(m.Host, "database:site-1")
		case "placeholder":
			m.consoleOnly = true
		case "disabled":
			data := strings.Replace(singleEmptyVPN, `"networks":[]`, `"networks":[{"networkName":"Staff","subnet":"10.11.12.0/24","routerIp":"10.11.12.1","routingAllowed":false}]`, 1)
			rows, err := parseSites([]byte(data), nil)
			if err != nil {
				t.Fatal(err)
			}
			v = rows[0]
		case "different-host":
			m.Host = "elsewhere"
			m.ID = targetID(m.Host, m.Reference)
		case "different-site":
			v.implicitDefault = false
			m.Reference = "east"
			m.ID = targetID(m.Host, m.Reference)
		case "verified-vpn":
			v.MissingNetworks = false
			v.Routes = []string{"10.22.33.0/24"}
		case "link", "account":
			m.Source = change
		}
		rows, err := inventory([]site{v}, []site{m}, nil)
		if err != nil {
			t.Fatal(change, err)
		}
		idx := slices.IndexFunc(rows, func(s site) bool { return s.ID == v.ID })
		if idx < 0 || rows[idx].CanLoadLANs || !slices.Equal(rows[idx].Routes, v.Routes) {
			t.Fatal("changed VPN choice", change, rows)
		}
		if _, err := chooseRoutes(rows[idx], m.Routes, nil); err == nil {
			t.Fatal("accepted unverified routes", change)
		}
	}
}

func TestVPNRejectsAmbiguousNetworkList(t *testing.T) {
	a, err := parseSites([]byte(singleEmptyVPN), nil)
	if err != nil {
		t.Fatal(err)
	}
	b := a[0]
	b.MissingNetworks = false
	if _, err = combine(append(a, b), nil); err != errDirectory {
		t.Fatal("conflicting gateway permissions accepted")
	}
}

func TestManagerScopeExplainsLimitedAccessAndKeepsValidLocations(t *testing.T) {
	s := inventorySession(t, func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case managedSites:
			return reply(200, `{"data":[
            {"hostId":"first","siteId":"db","meta":{"name":"default","desc":"Warehouse"}},
            {"hostId":"second","siteId":"db2","meta":"unavailable"},
            {"hostId":"bad/id","siteId":"db-invalid"},
            {"hostId":"third","siteId":"db3","meta":{"name":"default","desc":"Head Office"}}
        ]}`)
		case managedHosts:
			return reply(200, `{"data":[]}`)
		case managedDevices:
			return reply(200, `{"data":[{"hostId":"third","devices":[{"model":"USW-48","mac":"aa1122334455","ip":"10.4.0.8"}]}]}`)
		case managedIdentity:
			return reply(200, `{"data":{"key":{"type":"ORG"},"principal":{"orgId":"private-fixture"},"reach":[{"surface":"connector","allowed":true,"applications":["protect"]}],"keyGrants":[{"surface":"connector","hosts":{"count":3,"wildcard":false},"apps":["protect"]}]}}`)
		}
		t.Fatal("no Network grant")
		return nil
	})
	r := s.handle(context.Background(), command{Op: "import", Key: "first-fixture"})
	if r.Error != "" || len(r.Sites) != 4 || r.Inventory.Managed != 3 || len(r.Inventory.Switches) != 1 {
		t.Fatal("scope omitted sites or devices", r.Error, r.Inventory.Managed)
	}
	for _, v := range r.Sites {
		if v.Host == "second" && (v.Source != "unresolved" || v.Reference != "") {
			t.Fatal("guessed site reference")
		}
		if v.Host == "third" && v.CanLoadLANs {
			t.Fatal("offered an explicitly denied LAN lookup")
		}
	}
	data, _ := json.Marshal(r.Inventory.Scopes[0])
	if !strings.Contains(string(data), `"network":false`) || !strings.Contains(string(data), `"skipped":1`) || !strings.Contains(string(data), `"consoles":3`) || strings.Contains(string(data), "private-fixture") {
		t.Fatal("incomplete permission report", string(data))
	}
}

func TestAuthorizedNetworkCanReadDevicesWhenCloudListIsRestricted(t *testing.T) {
	s := inventorySession(t, func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case managedSites:
			return reply(200, `{"data":[{"hostId":"branch","siteId":"db","meta":{"name":"default"}}]}`)
		case managedHosts:
			return reply(200, `{"data":[]}`)
		case managedDevices:
			return reply(403, `{}`)
		case managedIdentity:
			return reply(200, `{"data":{"key":{"type":"ORG"},"grants":{"hosts":{"count":1,"wildcard":false}},"reach":[{"surface":"connector","allowed":true,"applications":["network"]}]}}`)
		}
		const path = "/v1/connector/consoles/branch/network/integration/v1/sites"
		switch req.URL.Path {
		case path:
			return reply(200, `{"offset":0,"count":1,"totalCount":1,"data":[{"id":"one","internalReference":"default","name":"Warehouse"}]}`)
		case path + "/one/devices":
			return reply(200, `{"offset":0,"count":1,"totalCount":1,"data":[{"model":"USW Pro 48 PoE","macAddress":"aa1133557799","ipAddress":"10.0.1.3","features":["switching"]}]}`)
		}
		t.Fatal("unexpected request")
		return nil
	})
	r := s.handle(context.Background(), command{Op: "import", Key: "first-fixture"})
	if r.Error != "" || len(r.Inventory.Switches) != 1 || r.Inventory.Switches[0].Site != "branch" || r.Inventory.Scopes[0].DeviceIssue != "denied" {
		t.Fatal("independent Network inventory unavailable")
	}
	data, _ := json.Marshal(r.Inventory.Scopes[0])
	if !strings.Contains(string(data), `"network":true`) || !strings.Contains(string(data), `"network_hosts":1`) {
		t.Fatal("missing Network scope")
	}
}

func TestImperfectDeviceMetadataDoesNotHideOtherSwitches(t *testing.T) {
	badPage := false
	s := inventorySession(t, func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case managedSites:
			return reply(200, `{"data":[{"hostId":"gw","siteId":"doc","meta":{"name":"default"}}]}`)
		case managedHosts:
			return reply(200, `{"data":[{"id":"gw","name":"Office","controllers":["network"],"devices":[{"id":"111122223333","model":"USW 8","ip":"10.1.1.11"}]}]}`)
		case managedIdentity:
			return reply(200, `{"data":{"key":{"type":"ORG"}}}`)
		case managedDevices:
			if badPage {
				return reply(403, `{}`)
			}
			return reply(200, `{"data":[
                {"hostId":"gw","devices":[{"type":"usw","mac":"111122224444","state":1,"ip":"10.1.1.12","version":{"version":"v7"}}]},
                {"hostId":"bad/value","devices":[{"type":"usw","mac":"111122225555"}]},
                {"hostId":"gw","devices":[{"model":"USW-Pro-48-PoE","id":"111122226666","status":"online","ip":"10.1.1.13"}]}
            ]}`)
		}
		t.Fatal("unexpected lookup")
		return nil
	})
	r := s.handle(context.Background(), command{Op: "import", Key: "first-fixture"})
	if r.Error != "" || len(r.Inventory.Switches) != 3 || r.Inventory.Scopes[0].Skipped != 1 {
		t.Fatal("lost independent switches or counted bad host", len(r.Inventory.Switches), r.Error)
	}
	for _, dev := range r.Inventory.Switches {
		if dev.Site != "gw" || dev.MAC == "111122225555" || (dev.MAC == "111122224444" && dev.Status != "unknown") {
			t.Fatal("invalid device binding", dev)
		}
	}
	badPage = true
	r = s.handle(context.Background(), command{Op: "reload"})
	if r.Error != "" || r.Inventory.Scopes[0].DeviceIssue != "denied" || len(r.Inventory.Switches) != 1 || r.Inventory.Switches[0].MAC != "111122223333" {
		t.Fatal("lost current host data or kept stale cloud list")
	}
}

func TestImplicitVPNDefaultOnSharedConsoleNeedsAnExactMatch(t *testing.T) {
	for _, id := range []string{"", "studio-db"} {
		rows, err := parseSites([]byte(`{"data":[{"hostId":"shared","hostName":"Office","connectionState":"CONNECTED","sites":[{"siteId":"`+id+`","networks":[]}]}]}`), nil)
		if err != nil {
			t.Fatal(err)
		}
		main := newSite("shared", "default", "Main")
		main.databaseID, main.Source, main.CanLoadLANs = "main-db", "manager", true
		main.Routes = []string{"10.11.10.0/24"}
		studio := newSite("shared", "studio", "Studio")
		studio.databaseID, studio.Source, studio.CanLoadLANs = "studio-db", "manager", true
		studio.Routes = []string{"10.11.11.0/24"}
		merged, err := mergeDirectory(rows, nil, []site{main, studio}, nil)
		if err != nil {
			t.Fatal(err)
		}
		for _, v := range merged {
			if !v.Online {
				continue
			}
			if id == "" && (v.CanLoadLANs || len(v.Routes) > 0) {
				t.Fatal("unconfirmed default received a LAN from its sibling")
			}
			if id != "" && (v.Reference != "studio" || !slices.Equal(v.Routes, studio.Routes)) {
				t.Fatal("explicit database identity lost")
			}
		}
	}
}
