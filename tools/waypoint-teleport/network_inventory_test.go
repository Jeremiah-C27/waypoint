package main

import (
	"context"
	"net/http"
	"slices"
	"strings"
	"testing"
)

func TestNetworkConnectorAssociatesSharedSitesByMAC(t *testing.T) {
	const base = "/v1/connector/consoles/shared:1/network/integration/v1/sites"
	ctx := context.Background()
	var endpoints []string
	var enabled = true
	var failed bool
	s := inventorySession(t, func(req *http.Request) *http.Response {
		if req.Header.Get("X-API-Key") != "first-fixture" {
			t.Fatal("key mixup")
		}
		switch req.URL.String() {
		case managedSites:
			return reply(200, `{"data":[{"hostId":"shared:1","siteId":"local-b","meta":{"name":"east","desc":"East"}},{"hostId":"shared:1","siteId":"local-a","meta":{"name":"west","desc":"West"}}]}`)
		case managedHosts:
			return reply(200, `{"data":[{"id":"shared:1","reportedState":{"name":"Office","controllers":[{"name":"network"}]}}]}`)
		case managedDevices:
			return reply(200, `{"data":[{"hostId":"shared:1","hostName":"Main","devices":[{"model":"USW-Pro-48-PoE","mac":"00:11:22:33:44:55","ip":"10.22.33.4","status":"online"}]}]}`)
		case managedIdentity:
			if enabled {
				return reply(200, `{"data":{"key":{"type":"ORG"},"reach":[{"surface":"connector","allowed":true,"applications":["protect","network"]}]}}`)
			}
			return reply(200, `{"data":{"key":{"type":"SITE_MANAGER"},"reach":[{"surface":"connector","allowed":true,"applications":["protect"]}]}}`)
		}
		endpoints = append(endpoints, req.URL.Path)
		if req.URL.RawQuery != "limit=100&offset=0" {
			t.Fatal("unexpected parameters")
		}
		switch req.URL.Path {
		case base:
			return reply(200, `{"offset":0,"count":3,"totalCount":3,"data":[{"id":"local-a","internalReference":"east","name":"East"},{"id":"local-b","internalReference":"west","name":"West"},{"id":"local-c","internalReference":"south","name":"South"}]}`)
		case base + "/local-a/devices":
			if failed {
				return reply(429, `{}`)
			}
			return reply(200, `{"offset":0,"count":2,"totalCount":2,"data":[{"model":"Switch Pro 48","macAddress":"001122334455","ipAddress":"10.22.33.4","firmwareVersion":"7.4.2","features":["switching"]},{"model":"UDM","macAddress":"001122334456","features":["switching","gateway"]}]}`)
		case base + "/local-b/devices":
			return reply(200, `{"offset":0,"count":1,"totalCount":1,"data":[{"model":"New hardware","macAddress":"00:11:22:33:44:77","features":["switching"],"ipAddress":"10.22.33.4","state":"ONLINE"}]}`)
		case base + "/local-c/devices":
			return reply(200, `{"offset":0,"count":0,"totalCount":0,"data":[]}`)
		}
		t.Fatal("extra request")
		return nil
	})
	r := s.handle(ctx, command{Op: "import", Key: "first-fixture"})
	if r.Error != "" || len(r.Sites) != 4 || r.Inventory.Managed != 3 || len(r.Inventory.Switches) != 3 || len(switchRows(r.Inventory.Switches)) != 2 || r.Inventory.Scopes[0].Switches != 3 || r.Inventory.Scopes[0].Partial || len(endpoints) != 4 {
		t.Fatalf("bad inventory %+v %s", r.Inventory, r.Error)
	}
	for _, d := range r.Inventory.Switches {
		if d.Kind == "gateway" {
			if d.Model != "UDM" || d.Site != targetID("shared:1", "east") {
				t.Fatal("incorrect UDM assignment", d)
			}
			continue
		}
		ref := "east"
		if strings.HasSuffix(d.MAC, "77") {
			ref = "west"
		} else if d.Version != "7.4.2" {
			t.Fatal("lost firmware")
		}
		if d.Site != targetID("shared:1", ref) || d.Address != "10.22.33.4" || d.Status != "online" {
			t.Fatal("incorrect site assignment", d)
		}
	}
	endpoints = nil
	failed = true
	r = s.handle(ctx, command{Op: "reload"})
	if r.Error != "" || !r.Inventory.Scopes[0].Partial || len(r.Inventory.Switches) != 1 || r.Inventory.Switches[0].Site != "" || !slices.Equal(endpoints, []string{base, base + "/local-a/devices"}) {
		t.Fatal("rate limit ignored or wrong site")
	}
	endpoints = nil
	enabled = false
	r = s.handle(ctx, command{Op: "reload"})
	if len(r.Sites) != 3 || r.Inventory.Scopes[0].Kind != "personal" || len(endpoints) != 0 || r.Inventory.Switches[0].Site != "" {
		t.Fatal("ignored connector scope or stale data")
	}
}

func TestDeviceOnlyScopeDoesNotInventNetworkSites(t *testing.T) {
	s := inventorySession(t, func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case managedSites:
			return reply(403, "")
		case managedDevices:
			return reply(200, `{"data":[{"hostId":"gw:2","hostName":"Warehouse","devices":[{"type":"usw","id":"abc","name":"Distribution","ip":"10.9.9.2"}]}]}`)
		case managedIdentity:
			return reply(404, "")
		}
		t.Fatal("unexpected request")
		return nil
	})
	r := s.handle(context.Background(), command{Op: "import", Key: "first-fixture"})
	if r.Error != "" || r.Inventory.Scopes[0].SiteIssue != "denied" || len(r.Sites) != 1 || len(r.Inventory.Switches) != 1 || r.Inventory.Switches[0].Site != "" {
		t.Fatalf("wrong device-only scope %+v", r.Inventory)
	}
}

func TestNetworkConnectorReplacesPlaceholderWithAllConfirmedSites(t *testing.T) {
	const base = "/v1/connector/consoles/shared/network/integration/v1/sites"
	s := inventorySession(t, func(req *http.Request) *http.Response {
		switch req.URL.String() {
		case managedSites:
			return reply(200, `{"data":[]}`)
		case managedHosts:
			return reply(200, `{"data":[{"id":"shared","reportedState":{"hardware":{"shortname":"UDM"},"name":"Office"}}]}`)
		case managedDevices:
			return reply(200, `{"data":[]}`)
		case managedIdentity:
			return reply(200, `{"data":{"reach":[{"surface":"connector","allowed":true,"applications":["network"]}]}}`)
		}
		switch req.URL.Path {
		case base:
			return reply(200, `{"offset":0,"count":2,"totalCount":2,"data":[{"id":"site-a","internalReference":"default","name":"HQ"},{"id":"site-b","internalReference":"west","name":"West"}]}`)
		case base + "/site-a/devices":
			return reply(429, "")
		}
		t.Fatal("request after rate limit")
		return nil
	})
	r := s.handle(context.Background(), command{Op: "import", Key: "test-key"})
	if r.Error != "" || len(r.Sites) != 3 || !r.Inventory.Scopes[0].Partial || !slices.ContainsFunc(r.Sites, func(row site) bool {
		return row.Host == "shared" && row.Name == "HQ" && row.Reference == "default" && !row.consoleOnly
	}) {
		t.Fatal("confirmed locations lost when device lookup failed", r.Sites, r.Error)
	}
}
