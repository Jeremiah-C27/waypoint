package main

import (
	"context"
	"encoding/json"
	"net/http"
	"slices"
	"strings"
	"testing"
)

const switchJSON = `{"id":"test-device","name":"Rack A","model":"Test 48","ipAddress":"192.168.20.10","macAddress":"02:00:00:00:00:10","interfaces":{"ports":[{"idx":49},{"idx":50},{"idx":51},{"idx":52}]},"features":{"switching":{"lags":[{"id":"group-2","portIdxs":[52,51]},{"id":"group-1","portIdxs":[49,50]}]}}}`

func TestUniFiReadOnlyLAGSnapshotLooksUpOnlyOneSelectedSwitch(t *testing.T) {
	calls := 0
	const root = "/v1/connector/consoles/gw:123/network/integration/v1/sites"
	a := newAccount(responder(func(r *http.Request) *http.Response {
		calls++
		if r.URL.Scheme != "https" || r.URL.Host != "api.ui.com" || r.Method != "GET" ||
			r.Header.Get("X-API-Key") != "fixture" || r.Header.Get("Authorization") != "" || r.Header.Get("Cookie") != "" {
			t.Fatal("wrong authentication context")
		}
		switch r.URL.Path {
		case root:
			return reply(200, `{"offset":0,"count":2,"totalCount":2,"data":[{"internalReference":"branch","id":"selected"},{"internalReference":"default","id":"different"}]}`)
		case root + "/selected/devices":
			if r.URL.Query().Get("filter") != "ipAddress.eq('192.168.20.10')" || r.URL.Query().Get("limit") != "2" {
				t.Fatal("missing device filter")
			}
			return reply(200, `{"offset":0,"count":1,"totalCount":1,"data":[{"id":"test-device","ipAddress":"192.168.20.10","macAddress":"02:00:00:00:00:10"}]}`)
		case root + "/selected/devices/test-device":
			return reply(200, switchJSON)
		default:
			t.Fatal("unexpected URI")
		}
		return nil
	}))
	s := supervisor{account: a}
	cmd := command{Op: "switchgroups", Key: "fixture", Address: "192.168.20.10", Links: "https://unifi.ui.com/consoles/gw:123/network/branch/devices"}
	r := s.handle(context.Background(), cmd)
	if calls != 3 || r.Error != "" || r.State != "groups" || r.Switch == nil || len(r.Switch.Groups) != 2 || !slices.Equal(r.Switch.Groups[0], []int{49, 50}) || !slices.Equal(r.Switch.Groups[1], []int{51, 52}) {
		t.Fatal("snapshot missing", r.Error)
	}
	if a.scopes[0] != nil || a.active {
		t.Fatal("switch read retained login")
	}
	cmd.Address = "192.168.20.10/24"
	if r := s.handle(context.Background(), cmd); r.Error != "switch_match" || calls != 3 {
		t.Fatal("non-specific address")
	}
}

func TestUniFiRejectsConflictingGroupsAndChangedDeviceIdentity(t *testing.T) {
	var original switchDetail
	if json.Unmarshal([]byte(switchJSON), &original) != nil {
		t.Fatal("fixture")
	}
	for _, bad := range []string{
		strings.Replace(switchJSON, "test-device", "other", 1),
		strings.Replace(switchJSON, "02:00:", "02:ff:", 1),
		strings.Replace(switchJSON, "192.168.20.10", "192.168.20.11", 1),
		strings.Replace(switchJSON, "49,50", "49,51", 1),
		strings.Replace(switchJSON, "49,50", "49,77", 1),
		strings.Replace(switchJSON, "49,50", "49,49", 1),
		strings.Replace(switchJSON, "lags", "unreported", 1),
	} {
		var d switchDetail
		if json.Unmarshal([]byte(bad), &d) != nil {
			t.Fatal("fixture")
		}
		if v, err := d.snapshot(original.switchIdentity); err == nil || v != nil {
			t.Fatal("bad or absent membership accepted")
		}
	}
}
