package main

import (
	"context"
	"encoding/json"
	"net/http"
	"net/netip"
	"slices"
	"strings"
	"testing"
)

func TestNetworkLinkOnlyAcceptsAnExactTargetAndDropsThePage(t *testing.T) {
	const link = "https://unifi.ui.com/consoles/ABC%3A123/network/west/settings?tab=details#page"
	sites, err := linkSites("Shop | " + link + "\n" + link[:strings.Index(link, "ABC")] + "DEF/network/default/")
	if err != nil || len(sites) != 2 {
		t.Fatal(err)
	}
	i := slices.IndexFunc(sites, func(s site) bool { return s.Name == "Shop" })
	if i < 0 || sites[i].Reference != "west" || sites[i].Host != "ABC:123" || sites[i].Online || sites[i].Source != "link" {
		t.Fatal(sites)
	}
	data, _ := json.Marshal(sites)
	if strings.Contains(string(data), "settings") || strings.Contains(string(data), "details") {
		t.Fatal("page saved")
	}
	for _, bad := range []string{
		"http://unifi.ui.com/consoles/a/network/default", "https://unifi.ui.com.evil.test/consoles/a/network/default",
		"https://name@unifi.ui.com/consoles/a/network/default", "https://unifi.ui.com/consoles/a%2fb/network/default",
		"https://unifi.ui.com/consoles/a/network/..", "https://unifi.ui.com/consoles/../network/default",
		"https://unifi.ui.com/consoles/id/network/east%2Fwest", "https://teleport.ui.link/example",
		"https://unifi.ui.com/consoles/id/network/", "https://unifi.ui.com/", "foo", "", link + "\ninvalid",
	} {
		if rows, err := linkSites(bad); err != errLink || len(rows) != 0 {
			t.Fatal("invalid target accepted")
		}
	}
}

func TestManagerImportAndOnDemandLANsStayScopedToSelectedSite(t *testing.T) {
	const secret = "example-only"
	ctx := context.Background()
	const local = "/v1/connector/consoles/gw:2/network/integration/v1/sites"
	calls := 0
	a := newAccount(responder(func(r *http.Request) *http.Response {
		calls++
		if r.URL.Host != "api.ui.com" || r.URL.Scheme != "https" || r.Header.Get("X-API-Key") != secret || r.Header.Get("Cookie") != "" || r.Header.Get("Authorization") != "" || r.Method != "GET" {
			t.Fatal("non-isolated manager request")
		}
		switch r.URL.Path {
		case "/v1/sites":
			if r.URL.Query().Get("pageSize") != "100" {
				t.Fatal("page size")
			}
			if r.URL.Query().Get("nextToken") == "a&b" {
				return reply(200, `{"data":[{"siteId":"doc-2","hostId":"gw:2","meta":{"name":"west","desc":"West"}}]}`)
			}
			return reply(200, `{"data":[{"siteId":"doc-1","hostId":"gw:1","meta":{"name":"default","desc":"Default"}}],"nextToken":"a&b"}`)
		case "/v1/devices", "/v1/whoami":
			return reply(200, `{"data":[]}`)
		case "/v1/hosts":
			return reply(200, `{"data":[{"id":"gw:1","reportedState":{"name":"A"}},{"id":"gw:2","reportedState":{"name":"B"}}]}`)
		case local:
			return reply(200, `{"offset":0,"count":2,"totalCount":2,"data":[{"id":"local-1","internalReference":"default"},{"id":"local-2","internalReference":"west"}]}`)
		case local + "/local-2/networks":
			return reply(200, `{"offset":0,"count":3,"totalCount":3,"data":[{"id":"net-a","name":"Staff","enabled":true,"management":"GATEWAY"},{"id":"net-b","name":"Teleport","enabled":true,"management":"GATEWAY"},{"id":"net-c","name":"Other","enabled":false,"management":"GATEWAY"}]}`)
		case local + "/local-2/networks/net-a":
			return reply(200, `{"id":"net-a","name":"Staff","enabled":true,"management":"GATEWAY","ipv4Configuration":{"hostIpAddress":"10.109.117.1","prefixLength":24}}`)
		}
		t.Fatal("unexpected destination", r.URL.Path)
		return nil
	}))
	s := supervisor{account: a}
	if r := s.handle(ctx, command{Op: "import", Key: secret}); r.Error != "expired" || calls != 0 {
		t.Fatal("session required")
	}
	u, _ := http.NewRequest("GET", loginURL, nil)
	a.active = true
	a.auth.Jar.SetCookies(u.URL, signedIn().Cookies())
	auto := newSite("gw:1", "default", "Original")
	auto.Online = true
	auto.Routes = []string{"10.108.108.0/24"}
	s.sites = []site{auto}
	a.automatic = s.sites
	r := s.handle(ctx, command{Op: "import", Key: secret})
	if r.Error != "" || len(r.Sites) != 2 || calls != 5 || r.Sites[1].Name != "Original" || !r.Sites[1].Online || !slices.Equal(r.Sites[1].Routes, auto.Routes) {
		t.Fatalf("import lost original %+v, calls=%d", r, calls)
	}
	target := r.Sites[0]
	if target.Name != "B · West" || target.Online || target.Source != "manager" || target.Reference != "west" || target.ID == "gw:2" {
		t.Fatal("mislabelled site")
	}
	r = s.handle(ctx, command{Op: "networks", ID: target.ID})
	if r.Error != "" || calls != 8 || !slices.Equal(r.Sites[0].Routes, []string{"10.109.117.0/24"}) {
		t.Fatalf("wrong LAN %+v", r)
	}
	if _, err := chooseRoutes(r.Sites[0], []string{"10.109.118.0/24"}, nil); err != errChanged {
		t.Fatal("LAN substitution")
	}
	r = s.handle(ctx, command{Op: "import", Links: "https://unifi.ui.com/consoles/gw:2/network/west"})
	if r.Error != "" || len(r.Sites) != 2 || r.Sites[0].Source != "manager" || !slices.Equal(r.Sites[0].Routes, []string{"10.109.117.0/24"}) {
		t.Fatalf("link displaced verified LANs %+v", r)
	}
	data, _ := json.Marshal(r)
	if strings.Contains(string(data), secret) {
		t.Fatal("key in reply")
	}
	key := a.scopes[0].key
	s.handle(ctx, command{Op: "logout"})
	if a.scopes[0] != nil || !slices.Equal(key, make([]byte, len(secret))) || a.managed != nil || a.links != nil || a.automatic != nil || s.sites != nil {
		t.Fatal("imports not cleared")
	}
}

func TestImportDoesNotFollowRedirectOrPublishFailedPages(t *testing.T) {
	calls := 0
	a := newAccount(responder(func(r *http.Request) *http.Response {
		calls++
		if r.URL.String() != managedSites {
			t.Fatal("redirect")
		}
		res := reply(302, "")
		res.Header.Set("Location", "https://example.org/")
		return res
	}))
	if _, err := a.managerSites(context.Background(), "test-placeholder"); err != errManager || calls != 1 {
		t.Fatal("redirect followed")
	}
	if _, err := a.managerSites(context.Background(), "abc\nxyz"); err != errKey || calls != 1 {
		t.Fatal("invalid key")
	}
}

func TestImportedManualLANsStillRequireValidNonOverlappingPrivateRoutes(t *testing.T) {
	s := newSite("one", "default", "Lab")
	s.Source = "link"
	if _, err := chooseRoutes(s, []string{"10.3.4.0/24"}, nil); err != nil {
		t.Fatal(err)
	}
	for _, bad := range [][]string{nil, {"0.0.0.0/0"}, {"127.0.0.1/32"}, {"192.168.0.0/15"}, {"10.0.0.1/24"}, {"10.0.0.0/16", "10.0.0.0/24"}} {
		if _, err := chooseRoutes(s, bad, nil); err == nil {
			t.Fatal("unsafe selection")
		}
	}
	if _, err := chooseRoutes(s, []string{"10.0.0.0/16"}, []netip.Prefix{netip.MustParsePrefix("10.0.0.0/24")}); err != errConflict {
		t.Fatal("overlap allowed")
	}
	s.Source = ""
	s.Online = true
	if _, err := chooseRoutes(s, []string{"10.3.4.0/24"}, nil); err != errChanged {
		t.Fatal("automatic directory bypassed")
	}
}

func TestManagerReplacementRebuildsReferencesFromTheOriginalDirectory(t *testing.T) {
	ctx := context.Background()
	a := newAccount(responder(func(r *http.Request) *http.Response {
		switch r.URL.String() {
		case accessURL:
			return reply(200, `{"identityId":"fixture","accessKeyId":"fixture","secretKey":"fixture","sessionToken":"fixture"}`)
		case hostsURL:
			return reply(200, `{"data":[{"hostId":"multi","connectionState":"CONNECTED","sites":[{"siteId":"doc","siteName":"Site A"},{"siteId":"other","internalReference":"default"}]}]}`)
		case managedSites:
			if r.Header.Get("X-API-Key") == "first" {
				return reply(200, `{"data":[{"hostId":"multi","siteId":"doc","meta":{"name":"west","desc":"West"}}]}`)
			}
			return reply(200, `{"data":[{"hostId":"multi","siteId":"doc","meta":{"name":"north","desc":"North"}}]}`)
		case accountHosts, remoteConsoles, managedDevices, managedIdentity:
			return reply(200, `{"data":[]}`)
		case managedHosts:
			return reply(200, `{"data":[]}`)
		}
		t.Fatal("unexpected request")
		return nil
	}))
	u, _ := http.NewRequest("GET", loginURL, nil)
	a.active = true
	a.auth.Jar.SetCookies(u.URL, signedIn().Cookies())
	s := supervisor{account: a}
	r := s.handle(ctx, command{Op: "reload"})
	if r.Error != "" || len(r.Sites) != 2 || !slices.ContainsFunc(r.Sites, func(row site) bool { return row.Source == "unresolved" && !row.Online }) {
		t.Fatalf("unresolved sibling not retained %+v", r)
	}
	for _, rev := range []struct{ key, ref string }{{"first", "west"}, {"second", "north"}} {
		r = s.handle(ctx, command{Op: "import", Key: rev.key})
		if r.Error != "" || len(r.Sites) != 2 || !slices.ContainsFunc(r.Sites, func(row site) bool { return row.Reference == rev.ref && row.Online && row.Source == "" }) {
			t.Fatalf("stale reference after replacing key %+v", r)
		}
	}
}

func TestRefreshDropsRevokedSiteReferencesAndPreservesExplicitLinks(t *testing.T) {
	ctx := context.Background()
	var allowed = true
	a := newAccount(responder(func(r *http.Request) *http.Response {
		switch r.URL.String() {
		case loginURL:
			return signedIn()
		case accessURL:
			return reply(200, `{"identityId":"test","accessKeyId":"test","secretKey":"test","sessionToken":"test"}`)
		case hostsURL:
			return reply(200, `{"data":[{"hostId":"auto","hostName":"Automatic","connectionState":"CONNECTED"}]}`)
		case managedSites:
			if !allowed {
				return reply(403, "")
			}
			return reply(200, `{"data":[{"hostId":"site:1","siteId":"doc","meta":{"name":"default","desc":"Warehouse"}}]}`)
		case accountHosts, remoteConsoles, managedDevices, managedIdentity:
			return reply(200, `{"data":[]}`)
		case managedHosts:
			return reply(403, "")
		}
		t.Fatal("unexpected request")
		return nil
	}))
	s := supervisor{account: a}
	if r := s.handle(ctx, command{Op: "login", User: "example", Password: "test-only"}); len(r.Sites) != 1 || r.Error != "" {
		t.Fatal("login", r)
	}
	if r := s.handle(ctx, command{Op: "import", Links: "https://unifi.ui.com/consoles/site:2/network/default"}); len(r.Sites) != 2 || r.Error != "" {
		t.Fatal("link import", r)
	}
	if r := s.handle(ctx, command{Op: "import", Key: "example"}); len(r.Sites) != 3 || r.Error != "" {
		t.Fatal("manager import", r)
	}
	if r := s.handle(ctx, command{Op: "reload"}); len(r.Sites) != 3 || r.Error != "" {
		t.Fatal("manager reload", r)
	}
	allowed = false
	key := a.scopes[0].key
	r := s.handle(ctx, command{Op: "reload"})
	if r.Error != "manager_key" || len(r.Sites) != 2 || slices.ContainsFunc(r.Sites, func(row site) bool { return row.Host == "site:1" }) || a.scopes[0] != nil || !slices.Equal(key, make([]byte, len(key))) {
		t.Fatal("stale manager key or inventory", r)
	}
}

func TestUnspecifiedSingleSiteCanBeResolvedOnlyByHostAndDatabaseID(t *testing.T) {
	auto, err := parseSites([]byte(`{"data":[{"hostId":"first","connectionState":"CONNECTED","sites":[{"siteId":"abc","networks":[{"subnet":"10.9.8.0/24","routerIp":"10.9.8.1","routingAllowed":true}]}]}]}`), nil)
	if err != nil || len(auto) != 1 {
		t.Fatal("cloud fixture")
	}
	manager := newSite("first", "west", "West")
	manager.databaseID = "abc"
	manager.Source = "manager"
	other := newSite("second", "east", "East")
	other.databaseID = "abc"
	other.Source = "manager"
	got, err := inventory(auto, []site{manager, other}, nil)
	if err != nil || len(got) != 2 || got[1].Reference != "west" || !got[1].Online || got[0].Online || !slices.Equal(got[1].Routes, []string{"10.9.8.0/24"}) || len(got[0].Routes) != 0 {
		t.Fatal("bad correlation", err, got)
	}
	if auto[0].Reference != "default" {
		t.Fatal("cloud source overwritten")
	}
}
