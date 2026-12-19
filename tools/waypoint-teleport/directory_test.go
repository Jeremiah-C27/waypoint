package main

import (
	"context"
	"net/http"
	"net/netip"
	"slices"
	"strings"
	"testing"
)

const firstHosts = `{"nextToken":"next+/= page","data":[{"hostId":"one","hostName":"Workshop","connectionState":"CONNECTED","sites":[{"networks":[{"networkName":"Default","subnet":"10.201.1.1/24","routerIp":"10.201.1.1","routingAllowed":true}]}]}]}`
const otherHosts = `{"data":[{"hostId":"two","hostName":"Workshop","connectionState":"CONNECTED","sites":[{"internalReference":"default","name":"East","networks":[{"networkName":"Studio","subnet":"10.202.1.0/24","routerIp":"10.202.1.1","routingAllowed":true}]},{"internalReference":"west","name":"West","networks":[{"networkName":"LAN","subnet":"10.203.1.0/24","routerIp":"10.203.1.1","routingAllowed":true}]}]},{"connectionId":"three","hostName":"HQ","connectionState":"DISCONNECTED"}]}`

func TestDirectoryPagesRetainEveryConsoleAndIsolateSites(t *testing.T) {
	pages := 0
	a := newAccount(responder(func(r *http.Request) *http.Response {
		pages++
		if r.Method != "GET" || r.URL.Host != "cloudaccess.svc.ui.com" || r.URL.Path != "/network-cloud/v2/sd-wan/hosts" || r.URL.Query().Get("withVpnConf") != "true" || !strings.HasPrefix(r.Header.Get("Authorization"), "AWS4-") || r.Header.Get("Cookie") != "" {
			t.Fatal("unexpected transport")
		}
		switch r.URL.Query().Get("nextToken") {
		case "":
			return reply(200, firstHosts)
		case "next+/= page":
			return reply(200, otherHosts)
		}
		t.Fatal("bad continuation")
		return nil
	}))
	rows, err := a.directory(context.Background(), grant{})
	if err != nil || len(rows) != 4 || pages != 2 {
		t.Fatalf("expected four targets across two pages, got %d and %d (%v)", len(rows), pages, err)
	}
	seen := map[string]bool{}
	for _, s := range rows {
		if seen[s.ID] || !identifier(s.ID) {
			t.Fatal("duplicated target")
		}
		seen[s.ID] = true
		if s.ID == "three" {
			if s.Online || len(s.Routes) > 0 {
				t.Fatal("offline console")
			}
			continue
		}
		if len(s.Routes) != 1 || !s.Online {
			t.Fatal("sites lost their individual routes")
		}
		if s.ID == "two" && s.Routes[0] != "10.202.1.0/24" {
			t.Fatal("wrong default site LAN")
		}
	}
	if !seen["one"] || !seen["two"] || !seen["three"] {
		t.Fatal("missing console")
	}
}

func TestDirectoryRejectsCycleWithoutDisclosingPartialRows(t *testing.T) {
	calls := 0
	a := newAccount(responder(func(r *http.Request) *http.Response {
		calls++
		if calls > 2 {
			t.Fatal("looping continuation")
		}
		return reply(200, `{"data":[],"nextToken":"same"}`)
	}))
	if rows, err := a.directory(context.Background(), grant{}); err != errDirectory || len(rows) > 0 || calls != 2 {
		t.Fatalf("cyclic page accepted, %v after %d", err, calls)
	}
}

func TestDirectoryDeduplicatesOnlyMatchingTargetsAndKeepsPrivateLANs(t *testing.T) {
	rows, err := parseSites([]byte(`{"data":[{"hostId":"gw","connectionState":"CONNECTED","sites":[{"networks":[{"networkName":"Teleport","subnet":"10.0.1.0/24","routerIp":"10.0.1.1","routingAllowed":true},{"subnet":"10.0.2.0/24","routerIp":"10.0.2.1"},{"subnet":"10.0.3.0/24","routerIp":"10.0.3.1","routingAllowed":true},{"subnet":"10.0.4.0/24","routerIp":"10.0.5.1","routingAllowed":true}]}]}]}`), []netip.Prefix{netip.MustParsePrefix("10.0.3.0/28")})
	if err != nil || len(rows) != 1 || !slices.Equal(rows[0].Routes, []string{"10.0.3.0/24"}) || !slices.Equal(rows[0].Conflicts, rows[0].Routes) {
		t.Fatal(rows, err)
	}
}
