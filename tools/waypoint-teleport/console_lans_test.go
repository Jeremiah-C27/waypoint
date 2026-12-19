package main

import (
	"context"
	"encoding/json"
	"net"
	"slices"
	"strings"
	"testing"
	"time"
)

func TestConsoleLANConfig(t *testing.T) {
	var cfg networkConfig
	if err := json.Unmarshal([]byte(`{"meta":{"rc":"ok"},"data":[
 {"name":"Office","site_id":"db1","purpose":"corporate","ip_subnet":"10.22.7.1/24","enabled":true},
 {"name":"Other","purpose":"corporate","ip_subnet":"10.22.7.2/24"},
 {"purpose":"guest","ip_subnet":"192.168.23.1/24"},
 {"name":"Teleport","purpose":"corporate","ip_subnet":"10.3.0.1/24"},
 {"purpose":"wan","ip_subnet":"192.168.0.1/24"},
 {"purpose":"vpn-client","ip_subnet":"10.11.0.1/24"},
 {"purpose":"corporate","vlan_only":true,"ip_subnet":"10.17.0.1/24"},
 {"purpose":"corporate","ip_subnet":"10.18.0.1/24","enabled":false},
 {"purpose":"corporate","ip_subnet":"192.0.2.1/24"},
 {"purpose":"guest","ip_subnet":"10.7.0.1/32"}
 ]}`), &cfg); err != nil {
		t.Fatal(err)
	}
	target := newSite("a", "default", "Home")
	target.databaseID = "db1"
	rows, err := cfg.privateLANs(target)
	if err != nil || !slices.Equal(rows, []string{"10.22.7.0/24", "192.168.23.0/24"}) {
		t.Fatal(rows, err)
	}
	target.databaseID = "db2"
	if rows, err = cfg.privateLANs(target); err != errChanged || len(rows) != 0 {
		t.Fatal("cross-site data")
	}
	cfg.Meta.RC = "error"
	if _, err = cfg.privateLANs(target); err != errProtocol {
		t.Fatal("error interpreted as valid")
	}
}

func TestConsoleReadRequiresAccountSiteAndNoPolicy(t *testing.T) {
	a := newAccount(nil)
	a.subject = strings.Repeat("a", 64)
	target := newSite("a", "default", "Office")
	target.Source = "account"
	a.consoles = []site{target}
	s := supervisor{account: a, sites: []site{target}}
	if _, ok := s.accountTarget(target.ID, false); !ok {
		t.Fatal("matching site rejected")
	}
	if _, ok := s.accountTarget("wrong", false); ok {
		t.Fatal("unknown id accepted")
	}
	signedOut := supervisor{account: newAccount(nil)}
	if r := signedOut.handle(context.Background(), command{Op: "consolelans", ID: target.ID}); r.State != "signed_out" || r.Console != nil {
		t.Fatal("signed-out read")
	}
	a.blocked = map[string]bool{"a": true}
	if _, ok := s.accountTarget("a", false); ok {
		t.Fatal("blocked site")
	}
	a.blocked = nil
	s.sites[0].AccountNetworks = true
	if _, ok := s.accountTarget("a", false); ok {
		t.Fatal("explicit routing decision")
	}
	s.sites[0] = target
	a.consoles[0].Host = "b"
	if _, ok := s.accountTarget("a", false); ok {
		t.Fatal("same name on different host")
	}
	a.consoles[0] = target
	s.sites[0].Reference = "../other"
	if _, ok := s.accountTarget("a", false); ok {
		t.Fatal("invalid site reference")
	}
}

func TestConsoleReadIsLimitedToTheSelectedSite(t *testing.T) {
	for _, status := range []int{200, 403} {
		client, server := net.Pipe()
		deadline := time.Now().Add(3 * time.Second)
		client.SetDeadline(deadline)
		server.SetDeadline(deadline)
		done := make(chan error, 1)
		go func() { defer server.Close(); done <- fakeConsole(server, false, "", "west", status) }()
		var cfg networkConfig
		target := newSite("site:2", "west", "Office")
		code, err := consoleExchange(client, "user:1", target, nil, &cfg)
		client.Close()
		if e := <-done; e != nil {
			t.Fatal(e)
		}
		if err != nil || code != status {
			t.Fatal(err, code)
		}
		if code == 200 {
			rows, e := cfg.privateLANs(target)
			if e != nil || !slices.Equal(rows, []string{"10.19.20.0/24"}) {
				t.Fatal(e, rows)
			}
		}
	}
}

func TestDetailedDevicesAreSiteScoped(t *testing.T) {
	var reply deviceList
	if err := json.Unmarshal([]byte(`{"meta":{"rc":"ok"},"data":[
  {"type":"usw","model":"US48P500","name":"Floor A","site_id":"x","state":1,"mac":"00:11:22:33:44:55","ip":"10.1.0.3","snmp_community":"test-exclude"},
  {"type":"usw","model":"US48P500","name":"Floor B","site_id":"x","state":0,"mac":"00:11:22:33:44:56","ip":"10.1.0.4"},
  {"type":"uap","model":"U7NHD","site_id":"x","state":5,"mac":"00:11:22:33:44:57","ip":"203.0.113.6"},
  {"type":"udm","site_id":"x","state":1,"mac":"00:11:22:33:44:58","ip":"10.1.0.1"},
  {"type":"usw","adopted":false,"mac":"00:11:22:33:44:59","ip":"10.1.0.9"}
  ]}`), &reply); err != nil {
		t.Fatal(err)
	}
	target := newSite("h", "default", "Branch")
	devices, state := reply.inventory(target)
	if state != "read" || len(devices) != 4 || devices[0].Address != "10.1.0.3" || devices[0].Status != "online" || devices[1].Address != "10.1.0.4" || devices[1].Status != "offline" || devices[2].Address != "" || devices[2].Status != "unknown" || devices[2].Kind != "ap" || devices[3].Kind != "gateway" {
		t.Fatal(devices, state)
	}
	body, _ := json.Marshal(devices)
	if strings.Contains(string(body), "test-exclude") {
		t.Fatal("unexpected field")
	}
	reply.Data[0].LegacySite = "different"
	if got, _ := reply.inventory(target); len(got) > 0 {
		t.Fatal("mixed sites")
	}
}

func TestDeviceOnlyReadCannotChangeRoutePolicy(t *testing.T) {
	a := newAccount(nil)
	target := newSite("a", "default", "A")
	target.Source = "account"
	target.AccountNetworks = true
	a.consoles = []site{target}
	s := supervisor{account: a, sites: []site{target}}
	if _, ok := s.accountTarget(target.ID, false); ok {
		t.Fatal("overrode LAN policy")
	}
	if _, ok := s.accountTarget(target.ID, true); !ok {
		t.Fatal("device read rejected")
	}
	a.blocked = map[string]bool{"a": true}
	if _, ok := s.accountTarget(target.ID, true); ok {
		t.Fatal("blocked site")
	}
}
