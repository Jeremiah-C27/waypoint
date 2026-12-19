package main

import (
	"context"
	"encoding/json"
	"net/http"
	"strings"
	"testing"
	"time"
)

func TestKeylessInventoryIsNotRouteAuthorization(t *testing.T) {
	var catalog consoleCatalog
	hosts, err := consoleRows([]byte(`{"data":[
 {"id":"one","name":"Office","model":"UCG-Max","reportedState":{"applications":{"network":{"networks":[{"name":"Staff","ip_subnet":"10.12.5.1/24","vlan":"33"}],"devices":[{"model":"USW-Pro-48","id":"sw1"}]}}}},
 {"id":"two","name":"Office","fabric":{"sites":[
 {"hostId":"two","internalReference":"default","networks":[{"networkName":"Users","subnet":"172.30.1.9/24","vlanId":34,"routingAllowed":false},{"name":"Lab","vlanId":555}],"devices":[{"id":"sw2","model":"USW-Pro-48"}]},
 {"hostId":"another","internalReference":"default","networks":[{"name":"Other","vlanId":99}]}]}},
 {"id":"shared","type":"network-server","networks":[{"name":"Cannot assign","vlanId":12}],"sites":[{"internalReference":"a"},{"internalReference":"b"}]},
 {"id":"empty","model":"UCG-Max","name":"Office"}
 ]}`))
	if err != nil {
		t.Fatal(err)
	}
	for _, h := range hosts {
		if err = catalog.collect(h, "account"); err != nil {
			t.Fatal(err)
		}
	}
	if len(catalog.sites) != 5 {
		t.Fatalf("missing sites %v", catalog.sites)
	}
	a := newAccount(responder(func(*http.Request) *http.Response { t.Fatal("unexpected network request"); return nil }))
	a.consoles, a.consoleSwitches = catalog.sites, catalog.devices
	s := a.inventoryReader().snapshot(context.Background(), a.consoles, false, 0)
	if len(switchRows(s.Switches)) != 2 || len(s.Switches) != 4 || len(s.Rows[0].Networks) != 1 || s.Rows[0].Networks[0].Subnet != "10.12.5.0/24" || s.Rows[0].Networks[0].VLAN != 33 || len(s.Rows[1].Networks) != 2 || s.Rows[1].Networks[0].VLAN != 34 || s.Rows[1].Networks[1].VLAN != 555 {
		t.Fatalf("bad site mapping %+v", s)
	}
	for _, r := range s.Rows[2:] {
		if r.NetworkState != "absent" || len(r.Networks) != 0 {
			t.Fatal("unscoped network was assigned to a site")
		}
	}
	for _, r := range a.consoles {
		if len(r.Routes) != 0 {
			t.Fatal("inventory changed allowed routes")
		}
	}
}

func TestInventoryPermissionsAndDeviceReadsAreIndependent(t *testing.T) {
	for _, tc := range []struct {
		code              int
		networks, devices string
	}{{403, "denied", "read"}, {429, "limited", "limited"}, {500, "unavailable", "read"}, {200, "read", "read"}} {
		a := newAccount(responder(func(req *http.Request) *http.Response {
			if req.Header.Get("X-API-Key") != "fixture" || req.Header.Get("Cookie") != "" || req.Method != "GET" {
				t.Fatal("incorrect inventory permissions")
			}
			const root = "/v1/connector/consoles/two/network/integration/v1/sites"
			switch req.URL.Path {
			case root:
				return reply(200, `{"offset":0,"count":2,"totalCount":2,"data":[{"id":"one","internalReference":"other"},{"id":"two","internalReference":"default"}]}`)
			case root + "/two/networks":
				return reply(tc.code, `{"offset":0,"count":2,"totalCount":2,"data":[{"id":"a","enabled":true,"management":"GATEWAY","vlanId":2},{"id":"b","management":"SWITCH","enabled":true,"vlanId":5}]}`)
			case root + "/two/networks/a":
				return reply(200, `{"id":"a","enabled":true,"management":"GATEWAY","ipv4Configuration":{"hostIpAddress":"10.9.8.1","prefixLength":24}}`)
			case root + "/two/devices":
				return reply(200, `{"offset":0,"count":1,"totalCount":1,"data":[{"model":"USW-Pro-48","id":"sw2"}]}`)
			}
			t.Fatal("unexpected site")
			return nil
		}))
		yes := true
		a.managed = []site{newSite("two", "default", "Office")}
		a.scopes[0] = &managerScope{key: []byte("fixture"), sites: a.managed, summary: scopeReport{Kind: "organization", Network: &yes}}
		snapshot := a.inventoryReader().snapshot(context.Background(), a.managed, false, 0)
		row := snapshot.Rows[0]
		if row.NetworkState != tc.networks || row.DeviceState != tc.devices || (tc.code != 429 && len(snapshot.Switches) != 1) || (tc.code == 200 && (len(row.Networks) != 2 || row.Networks[0].Subnet != "10.9.8.0/24" || row.Networks[0].VLAN != 2 || row.Networks[1].VLAN != 5)) {
			t.Fatalf("bad connector result %+v", snapshot)
		}
		body, _ := json.Marshal(snapshot)
		if strings.Contains(string(body), "fixture") || string(a.scopes[0].key) != "fixture" {
			t.Fatal("bad scope isolation")
		}
	}
}

func TestInventoryJobDoesNotOwnTunnelOrSession(t *testing.T) {
	started, stopped := make(chan struct{}), make(chan struct{})
	a := newAccount(responder(func(req *http.Request) *http.Response {
		if req.URL.String() == loginURL {
			return signedIn()
		}
		close(started)
		<-req.Context().Done()
		close(stopped)
		return reply(403, "{}")
	}))
	ctx := context.Background()
	if a.login(ctx, "example", "fixture") != nil {
		t.Fatal("login")
	}
	a.subject = strings.Repeat("1", 64)
	s := supervisor{account: a, sites: []site{newSite("two", "default", "Office")}, worker: &worker{}, activeID: "two"}
	watch := inventoryLoop{enabled: true}
	watch.begin(ctx, &s, true)
	select {
	case <-started:
	case <-time.After(2 * time.Second):
		t.Fatal("refresh did not start")
	}
	if s.worker == nil || s.activeID != "two" || s.handle(ctx, command{Op: "reload"}).State != "busy" {
		t.Fatal("lost active worker boundary")
	}
	result := watch.result
	watch.stop()
	select {
	case <-stopped:
	case <-time.After(2 * time.Second):
		t.Fatal("did not cancel")
	}
	select {
	case <-result:
	case <-time.After(2 * time.Second):
		t.Fatal("job did not finish")
	}
	if !a.signedIn() || s.worker == nil || s.activeID != "two" || watch.result != nil {
		t.Fatal("inventory affected tunnel or login")
	}
}
