package main

import (
	"context"
	"net/http"
	"os"
	"slices"
	"strings"
	"testing"
)

func TestNetworkServerLinkRoundTrip(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("APPDATA", dir)
	t.Setenv("XDG_CONFIG_HOME", dir)
	login := func() (*supervisor, response) {
		return firstSignIn(t, singleEmptyVPN, func(r *http.Request) *http.Response {
			if r.URL.String() != accountHosts {
				t.Fatal("unexpected request")
			}
			return reply(200, `{"data":[{"id":"alpha:123","name":"West","type":"ucore"},{"id":"beta:456","type":"network-server","name":"East","sites":[{"internalReference":"branch"}]}]}`)
		})
	}
	s, r := login()
	find := func(host string) site {
		t.Helper()
		if r.Error != "" || len(r.Sites) != 3 {
			t.Fatal(r.Error, r.Sites)
		}
		for _, v := range r.Sites {
			if v.Host == host {
				return v
			}
		}
		t.Fatal("missing target")
		return site{}
	}
	if !find("beta:456").NetworkServer {
		t.Fatal("server metadata ignored")
	}
	ctx := context.Background()
	const corrected = "https://unifi.ui.com/network-servers/alpha:123/network/default"
	const dashboard = "https://unifi.ui.com/consoles/alpha:123/network/default/dashboard"
	r = s.handle(ctx, command{Op: "import", Links: dashboard, Remember: true})
	if v := find("alpha:123"); v.NetworkServer || v.Name != "West" || len(v.Routes) != 0 {
		t.Fatal(v)
	}
	r = s.handle(ctx, command{Op: "import", Links: corrected + "/settings?drop=value#page", Remember: true})
	if v := find("alpha:123"); !v.NetworkServer || v.Name != "West" || v.ID != "alpha:123" || r.Inventory.SavedLinks != 1 || !r.Inventory.Links[0].NetworkServer {
		t.Fatal(v)
	}
	path, _ := linkPath(r.Inventory.Subject)
	raw, err := os.ReadFile(path)
	if err != nil || strings.ContainsAny(string(raw), "/?#") || strings.Contains(string(raw), "drop") {
		t.Fatal("retained URL data")
	}
	s.handle(ctx, command{Op: "logout"})
	s, r = login()
	if v := find("alpha:123"); !v.NetworkServer || v.Name != "West" || v.Online || v.CanLoadLANs {
		t.Fatal(v)
	}
	r = s.handle(ctx, command{Op: "import", Links: "North | " + corrected + "\nhttps://unifi.ui.com/consoles/beta:456/network/branch/dashboard", Remember: true})
	r = s.handle(ctx, command{Op: "reload"})
	if v := find("alpha:123"); !v.NetworkServer || v.Name != "North" || find("beta:456").NetworkServer || find("beta:456").Source != "account" {
		t.Fatal(v)
	}
	r = s.handle(ctx, command{Op: "deletesite", ID: "alpha:123"})
	if r.Error != "" || len(r.Sites) != 2 || r.Inventory.SavedLinks != 1 {
		t.Fatal("removal", r)
	}
	for _, bad := range []string{strings.Replace(corrected, "network-servers", "controllers", 1), strings.Replace(corrected, "alpha:123", "x%2fy", 1), strings.Replace(corrected, "ui.com/", "ui.com.invalid/", 1), corrected + "\n" + dashboard} {
		if _, err := linkSites(bad); err == nil {
			t.Fatal("accepted invalid or conflicting URL")
		}
	}
}

func TestDashboardImportPreservesKnownConsole(t *testing.T) {
	s, r := firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response {
		return reply(200, `[{"id":"console:77","name":"Office","model":"UCG-Max"}]`)
	})
	for _, cmd := range []command{{Op: "import", Links: "https://unifi.ui.com/consoles/console:77/network/default/dashboard"}, {Op: "reload"}} {
		r = s.handle(context.Background(), cmd)
		if r.Error != "" || len(r.Sites) != 2 || !slices.ContainsFunc(r.Sites, func(v site) bool {
			return v.Host == "console:77" && v.Name == "Office" && v.Source == "account" && !v.NetworkServer
		}) {
			t.Fatal("dashboard lost its account name", r.Sites)
		}
	}
}

func TestNormalLoginWithExplicitAccountNetworks(t *testing.T) {
	s, r := firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response {
		if req.URL.String() != accountHosts {
			t.Fatal("unexpected request")
		}
		return reply(200, `{"data":[{"id":"server","type":"network-server","controllers":[{"name":"network","sites":[
   {"internalReference":"default","networks":[{"networkName":"Admin","routerIp":"10.219.10.1","subnet":"10.219.10.1/24","routingAllowed":true},{"networkName":"Teleport","routerIp":"10.219.11.1","subnet":"10.219.11.0/24","routingAllowed":true},{"routerIp":"10.219.12.1","subnet":"10.219.12.0/24","routingAllowed":false}]},
   {"internalReference":"branch","networks":[{"routerIp":"10.219.13.1","subnet":"10.219.13.0/24","routingAllowed":false}]}
  ]}]},{"id":"primary","sites":[{"internalReference":"default","networks":[{"routerIp":"10.219.14.1","subnet":"10.219.14.0/24","routingAllowed":true}]}]},
  {"id":"bare","sites":[{"siteId":"db","networks":[{"routerIp":"10.219.15.1","subnet":"10.219.15.0/24","routingAllowed":true}]}]}]}`)
	})
	for _, op := range []string{"import", "reload"} {
		c := command{Op: op}
		if op == "import" {
			c.Links = "https://unifi.ui.com/network-servers/server/network/default/dashboard"
		}
		r = s.handle(context.Background(), c)
		if r.Error != "" || len(r.Sites) != 4 {
			t.Fatal(r.Error, r.Sites)
		}
		for _, v := range r.Sites {
			switch v.ID {
			case "server":
				if !v.NetworkServer || !v.AccountNetworks || v.Online || !slices.Equal(v.Routes, []string{"10.219.10.0/24"}) {
					t.Fatal(v)
				}
			case targetID("server", "branch"):
				if _, err := chooseRoutes(v, []string{"10.219.13.0/24"}, nil); err == nil || !v.AccountNetworks {
					t.Fatal(v)
				}
			default:
				if len(v.Routes) != 0 || v.AccountNetworks {
					t.Fatal("leaked routes", v)
				}
			}
		}
	}
}

func TestAccountLANsFillOnlyExactEmptyVPNAndRefreshBeforeConnect(t *testing.T) {
	const account = `{"data":[{"id":"primary","controllers":{"network":{"sites":[{
		"siteId":"site-1","siteName":"default","networks":[
			{"routerIp":"10.211.7.1","subnet":"10.211.7.1/24","routingAllowed":true},
			{"routerIp":"10.211.8.1","subnet":"10.211.8.1/24","routingAllowed":false},
			{"routerIp":"10.211.9.1","subnet":"10.211.9.1/24"},
			{"routerIp":"10.211.1.1","subnet":"10.211.10.1/24","routingAllowed":true}
		]}]}}}]}`
	calls := 0
	s, r := firstSignIn(t, singleEmptyVPN, func(req *http.Request) *http.Response {
		if req.URL.String() != accountHosts || req.Header.Get("X-API-Key") != "" {
			t.Fatal("unexpected request")
		}
		calls++
		if calls > 1 {
			return reply(200, `{"data":[]}`)
		}
		return reply(200, account)
	})
	if len(r.Sites) != 1 || r.Inventory.AccountLANs != (lanCounts{Eligible: 1, NoFlag: 1, Denied: 1, Excluded: 1}) {
		t.Fatal(r.Sites, r.Inventory.AccountLANs)
	}
	v := r.Sites[0]
	if !v.Online || !v.MissingNetworks || !v.AccountNetworks || !v.resolvedFromAccount || v.CanLoadLANs || !slices.Equal(v.Routes, []string{"10.211.7.0/24"}) {
		t.Fatal(v)
	}
	if _, err := chooseRoutes(v, []string{"10.211.8.0/24"}, nil); err != errChanged {
		t.Fatal(err)
	}
	if _, err := s.connect(context.Background(), v.ID, v.Routes); err != errChanged || calls != 2 {
		t.Fatal(err, calls)
	}
}

func TestAccountLANsPreserveVPNRestrictions(t *testing.T) {
	vpn := newSite("host", "default", "Site")
	vpn.Online, vpn.vpnRecord, vpn.MissingNetworks = true, true, true
	account := vpn
	account.Source, account.Online, account.vpnRecord, account.MissingNetworks, account.AccountNetworks = "account", false, false, false, true
	account.Routes = []string{"10.77.0.0/24"}
	account.Conflicts = slices.Clone(account.Routes)
	for _, tc := range []struct {
		name   string
		change func(*site, *site)
		match  bool
	}{
		{"explicit reference", func(v, a *site) {}, true},
		{"offline", func(v, a *site) { v.Online = false }, false},
		{"all networks denied", func(v, a *site) { v.MissingNetworks = false }, false},
		{"no explicit VPN reference", func(v, a *site) { v.implicitDefault = true }, false},
		{"database mismatch", func(v, a *site) { v.databaseID = "a"; a.databaseID = "b" }, false},
		{"only one database ID", func(v, a *site) { a.databaseID = "b" }, false},
		{"different host", func(v, a *site) { a.Host = "other"; a.ID = "other" }, false},
		{"different site", func(v, a *site) { a.Reference = "other"; a.ID = targetID(a.Host, a.Reference) }, false},
		{"link", func(v, a *site) { a.Source = "link" }, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			v, a := vpn, account
			tc.change(&v, &a)
			rows, err := combine([]site{v}, []site{a})
			if err != nil {
				t.Fatal(err)
			}
			i := slices.IndexFunc(rows, func(r site) bool { return r.ID == v.ID })
			if i < 0 || rows[i].AccountNetworks != tc.match || (len(rows[i].Routes) > 0) != tc.match || (len(rows[i].Conflicts) > 0) != tc.match {
				t.Fatal(rows)
			}
		})
	}
}
