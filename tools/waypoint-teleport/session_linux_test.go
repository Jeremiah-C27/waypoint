package main

import (
	"bytes"
	"context"
	"encoding/json"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"slices"
	"testing"
	"time"

	"github.com/coder/websocket"
)

// Run the same command stream as the desktop against a synthetic account
// and loopback broker. The worker, STUN exchange, TUN and WireGuard are real.
func TestIsolatedSignInToDisconnect(t *testing.T) {
	for _, ref := range []string{"default", "west", "hq", "branch"} {
		t.Run(ref, func(t *testing.T) { isolatedSession(t, ref, false) })
	}
	t.Run("empty-vpn-with-matching-inventory", func(t *testing.T) { isolatedSession(t, "default", true) })
}

func isolatedSession(t *testing.T, ref string, emptyVPN bool) {
	endpoint, key, remote := isolatedGateway(t)
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
	who := deviceIdentity()
	broker := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ctx, cancel := context.WithTimeout(r.Context(), 5*time.Second)
		defer cancel()
		ws, err := websocket.Accept(w, r, &websocket.AcceptOptions{Subprotocols: []string{"mqtt"}})
		if err != nil {
			t.Error(err)
			return
		}
		defer ws.CloseNow()
		if err := fakeMQTT(websocket.NetConn(ctx, ws, websocket.MessageBinary), false, who.ID, ref); err != nil {
			t.Error(err)
		}
	}))
	defer broker.Close()
	loopback, _ := url.Parse(broker.URL)
	offerCh := make(chan offer, 1)
	account := newAccount(responder(func(req *http.Request) *http.Response {
		if req.URL.Host == mqttHost && req.URL.Path == "/mqtt" && req.URL.Query().Get("X-Amz-Signature") != "" {
			local := req.Clone(req.Context())
			local.URL.Scheme, local.URL.Host, local.Host = loopback.Scheme, loopback.Host, loopback.Host
			res, err := broker.Client().Transport.RoundTrip(local)
			if err == nil {
				return res
			}
			t.Error(err)
			return reply(500, "")
		}
		switch req.URL.String() {
		case loginURL:
			var fields map[string]string
			if json.NewDecoder(req.Body).Decode(&fields) == nil && fields["user"] == "test@example.org" && fields["password"] == "test-only" {
				if fields["token"] == "" {
					return reply(499, `{"mfa":true}`)
				}
				if fields["token"] == "012345" {
					return signedIn()
				}
			}
		case accessURL:
			if _, err := req.Cookie("UBIC_AUTH"); err == nil {
				return reply(200, `{"identityId":"user:1","accessKeyId":"example","secretKey":"fixture","sessionToken":"short"}`)
			}
		case remoteConsoles:
			return reply(200, `{"devices":[]}`)
		case hostsURL:
			if emptyVPN {
				return reply(200, `{"data":[{"hostId":"site:2","hostName":"Lab","connectionState":"CONNECTED","sites":[{"siteId":"record","networks":[]}]}]}`)
			}
			if ref != "default" {
				return reply(200, `{"data":[{"hostId":"site:1","hostName":"Lab","connectionState":"CONNECTED"}]}`)
			}
			return reply(200, `{"data":[{"hostId":"site:2","hostName":"Lab","connectionState":"CONNECTED","sites":[{"networks":[{"networkName":"LAN","subnet":"10.77.44.0/24","routerIp":"10.77.44.1","routingAllowed":true},{"networkName":"Separate","subnet":"10.75.66.0/24","routerIp":"10.75.66.1","routingAllowed":true}]}]}]}`)
		case managedSites:
			if emptyVPN && req.Header.Get("X-API-Key") == "fixture" {
				return reply(200, `{"data":[{"hostId":"site:2","siteId":"record","meta":{"name":"default","desc":"Main office"}}]}`)
			}
			if ref == "hq" && req.Header.Get("X-API-Key") == "fixture" {
				return reply(200, `{"data":[{"hostId":"site:2","siteId":"record","meta":{"name":"hq","desc":"Main office"}}]}`)
			}
		case accountHosts:
			if ref == "branch" {
				return reply(200, `{"data":[{"id":"site:2","hostName":"Office","sites":[{"siteId":"site-db","internalReference":"branch","devices":[{"model":"USW Pro 48 PoE","name":"Core","mac":"001122334455","ip":"10.77.44.10"}]}]}]}`)
			}
			return reply(200, `{"data":[]}`)
		case managedDevices:
			if emptyVPN {
				return reply(200, `{"data":[{"hostId":"site:2","devices":[{"id":"aa2233445566","model":"USW Pro 48 PoE","ip":"10.77.44.10"}]}]}`)
			}
			return reply(200, `{"data":[]}`)
		case managedHosts, managedIdentity:
			return reply(200, `{"data":[]}`)
		case managerURL + "/connector/consoles/site:2/network/integration/v1/sites?limit=100&offset=0":
			return reply(404, `{}`)
		case managerURL + "/connector/consoles/site:2/proxy/network/integration/v1/sites?limit=100&offset=0":
			return reply(200, `{"offset":0,"count":1,"totalCount":1,"data":[{"id":"local","internalReference":"`+ref+`"}]}`)
		case managerURL + "/connector/consoles/site:2/proxy/network/integration/v1/sites/local/networks?limit=100&offset=0":
			return reply(200, `{"offset":0,"count":1,"totalCount":1,"data":[{"id":"staff","name":"Staff","enabled":true,"management":"GATEWAY"}]}`)
		case managerURL + "/connector/consoles/site:2/proxy/network/integration/v1/sites/local/networks/staff":
			return reply(200, `{"id":"staff","name":"Staff","enabled":true,"management":"GATEWAY","ipv4Configuration":{"hostIpAddress":"10.77.44.1","prefixLength":24}}`)
		case cloudURL + "/teleport":
			var rpc struct {
				Token   string
				Payload struct {
					Secret string
					Method string `json:"request_type"`
					Client offer  `json:"client_info"`
				}
			}
			if json.NewDecoder(req.Body).Decode(&rpc) != nil || rpc.Token != "test" || rpc.Payload.Secret != "example" {
				break
			}
			switch rpc.Payload.Method {
			case "GET_ICE_CONFIGURATION":
				return reply(200, `{"teleportRequestId":"first"}`)
			case "CONNECT":
				offerCh <- rpc.Payload.Client
				return reply(200, `{"teleportRequestId":"second"}`)
			}
		case cloudURL + "/teleport/first":
			return reply(200, `{"response_type":"ICE_CONFIGURATION","ice_configuration":[]}`)
		case cloudURL + "/teleport/second":
			body, _ := json.Marshal(map[string]any{"response_type": "CONNECTED", "client_ip": remote.IP, "server_info": remote.Server})
			return reply(200, string(body))
		}
		t.Error("unexpected cloud request")
		return reply(403, "")
	}))
	reader, send, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	defer reader.Close()
	defer send.Close()
	receive, writer, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	defer receive.Close()
	defer writer.Close()
	exits := make(chan int, 1)
	go func() { exits <- serve(reader, writer, account) }()
	encoding, decoding := json.NewEncoder(send), json.NewDecoder(receive)
	var stages []string
	read := func(want string) response {
		t.Helper()
		for {
			var v response
			if err := decoding.Decode(&v); err != nil {
				t.Fatal(err)
			}
			if v.State == "progress" {
				stages = append(stages, v.Stage)
				continue
			}
			if v.State != want || v.Error != "" {
				t.Fatalf("expected %s, got %s (%s), stages %v", want, v.State, v.Error, stages)
			}
			return v
		}
	}
	transact := func(c command, want string) response {
		t.Helper()
		if err := encoding.Encode(c); err != nil {
			t.Fatal(err)
		}
		return read(want)
	}
	transact(command{Op: "login", User: "test@example.org", Password: "test-only"}, "mfa")
	verified := transact(command{Op: "verify", Code: "012345"}, "sites")
	sites := verified.Sites
	if len(sites) != 1 && ref != "branch" {
		t.Fatal("missing site")
	}
	id := "site:2"
	if emptyVPN {
		if !sites[0].Online || !sites[0].MissingNetworks || sites[0].CanLoadLANs || len(sites[0].Routes) > 0 || len(verified.Inventory.Switches) > 0 {
			t.Fatal("unexpected VPN directory")
		}
		merged := transact(command{Op: "import", Key: "fixture"}, "sites")
		if len(merged.Sites) != 1 || !merged.Sites[0].Online || !merged.Sites[0].CanLoadLANs || len(merged.Inventory.Switches) != 1 || merged.Inventory.Switches[0].Site != id {
			t.Fatal("inventory did not merge with VPN site")
		}
		loaded := transact(command{Op: "networks", ID: id}, "sites")
		if len(loaded.Sites) != 1 || !loaded.Sites[0].Online || !slices.Equal(loaded.Sites[0].Routes, []string{"10.77.44.0/24"}) || !slices.Equal(stages, []string{"directory", "inventory", "networks"}) {
			t.Fatal("online site could not read verified LANs")
		}
		stages = stages[:1]
	} else if ref == "default" {
		if sites[0].ID != id || len(sites[0].Routes) != 2 {
			t.Fatal("missing LAN")
		}
	} else if ref == "branch" {
		id = targetID("site:2", ref)
		if len(sites) != 2 || !slices.ContainsFunc(sites, func(s site) bool { return s.ID == id && s.Source == "account" && !s.Online }) || verified.Inventory == nil || len(verified.Inventory.Switches) != 1 || verified.Inventory.Switches[0].Site != id {
			t.Fatal("missing supplemental account branch or its switch")
		}
	} else if ref == "hq" {
		id = targetID("site:2", ref)
		sites = transact(command{Op: "import", Key: "fixture"}, "sites").Sites
		if len(sites) != 2 || !slices.ContainsFunc(sites, func(s site) bool { return s.ID == id && s.Source == "manager" && !s.Online }) {
			t.Fatal("expected the managed site alongside the cloud site")
		}
		sites = transact(command{Op: "networks", ID: id}, "sites").Sites
		if !slices.ContainsFunc(sites, func(s site) bool { return s.ID == id && slices.Equal(s.Routes, []string{"10.77.44.0/24"}) }) || !slices.Equal(stages, []string{"directory", "inventory", "networks"}) {
			t.Fatal("managed LAN missing", stages)
		}
		stages = stages[:1]
	} else {
		sites = transact(command{Op: "import", Links: "Lab | https://unifi.ui.com/consoles/site:2/network/west/settings"}, "sites").Sites
		id = targetID("site:2", "west")
		if len(sites) != 2 || slices.IndexFunc(sites, func(s site) bool { return s.ID == id && s.Source == "link" && !s.Online }) < 0 {
			t.Fatal("no imported site")
		}
		if !slices.Equal(stages, []string{"directory", "inventory"}) {
			t.Fatal("import", stages)
		}
		stages = stages[:1]
	}
	if err := encoding.Encode(command{Op: "connect", ID: id, Routes: []string{"10.77.44.0/24"}}); err != nil {
		t.Fatal(err)
	}
	select {
	case local := <-offerCh:
		acceptClient(t, endpoint, key, remote, local)
	case <-time.After(10 * time.Second):
		t.Fatal("no client offer")
	}
	link := read("connected")
	if link.Link == nil || link.Link.Handshake == 0 || link.ID != id || !slices.Equal(stages, []string{"directory", "checking", "approval", "gateway", "negotiating", "handshake"}) {
		t.Fatal("incomplete progress", stages)
	}
	before, err := ipCommand("route", "show")
	if err != nil {
		t.Fatal(err)
	}
	transact(command{Op: "refreshinventory"}, "inventory_refreshing")
	inventory := read("inventory_update").Snapshot
	if inventory == nil || inventory.Subject != verified.Inventory.Subject || len(inventory.Rows) != len(sites) {
		t.Fatal("missing inventory during the active session")
	}
	if ref == "branch" && (len(inventory.Switches) != 1 || inventory.Switches[0].Site != id) {
		t.Fatal("lost the branch switch")
	}
	if ref == "default" && !emptyVPN && len(inventory.Rows[0].Networks) != 2 {
		t.Fatal("missing advertised inventory")
	}
	routes, err := ipCommand("route", "show")
	if !bytes.Equal(before, routes) {
		t.Fatal("inventory changed the route table")
	}
	if err != nil || !bytes.Contains(routes, []byte("10.77.44.0/24 dev "+link.Link.Adapter)) || bytes.Contains(routes, []byte("10.75.66.")) || bytes.Contains(routes, []byte("default")) {
		t.Fatal("incorrect split routes")
	}
	if s := transact(command{Op: "status"}, "connected"); s.Link == nil || s.Link.Adapter != link.Link.Adapter {
		t.Fatal("link identity changed")
	}
	transact(command{Op: "disconnect"}, "sites")
	if _, err = net.InterfaceByName(link.Link.Adapter); err == nil {
		t.Fatal("adapter leaked")
	}
	transact(command{Op: "logout"}, "signed_out")
	send.Close()
	select {
	case code := <-exits:
		if code != 0 || account.active || account.loggedIn() || account.pending != nil {
			t.Fatal("did not sign out")
		}
	case <-time.After(5 * time.Second):
		t.Fatal("session stuck")
	}
}
