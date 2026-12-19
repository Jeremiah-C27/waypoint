package main

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/netip"
	"slices"
	"strings"
	"testing"
	"time"
)

type responder func(*http.Request) *http.Response

func (f responder) RoundTrip(r *http.Request) (*http.Response, error) { return f(r), nil }
func reply(code int, text string) *http.Response {
	return &http.Response{StatusCode: code, Header: make(http.Header), Body: io.NopCloser(strings.NewReader(text))}
}
func signedIn() *http.Response {
	r := reply(200, `{"username":"Fixture"}`)
	r.Header.Set("Set-Cookie", "UBIC_AUTH=fixture-session; Secure; HttpOnly; Domain=.ui.com; Path=/")
	return r
}

func TestLoginCodeAndDirectoryNeverForwardPassword(t *testing.T) {
	const hosts = `{"data":[{"hostId":"same-1","hostName":"Office","connectionState":"CONNECTED","sites":[{"networks":[{"networkName":"Users","subnet":"10.2.0.1/24","routerIp":"10.2.0.1","routingAllowed":true}]}]},{"hostId":"same-2","hostName":"Office","connectionState":"DISCONNECTED"}]}`
	var calls int
	a := newAccount(responder(func(r *http.Request) *http.Response {
		calls++
		var body []byte
		if r.Body != nil {
			body, _ = io.ReadAll(r.Body)
		}
		if r.URL.Scheme != "https" {
			t.Fatal("unexpected scheme")
		}
		switch calls {
		case 1, 2:
			if r.URL.String() != loginURL || r.Method != "POST" {
				t.Fatal("wrong login destination")
			}
			var v map[string]string
			if json.Unmarshal(body, &v) != nil || v["password"] != "fixture-not-real" || v["user"] != "a@example.org" {
				t.Fatal("bad login")
			}
			if calls == 1 {
				if v["token"] != "" {
					t.Fatal("premature MFA")
				}
				return reply(499, `{"mfa":true}`)
			}
			if v["token"] != "012345" {
				t.Fatal("incorrect second factor")
			}
			return signedIn()
		case 3:
			if r.URL.String() != accessURL || !strings.Contains(r.Header.Get("Cookie"), "fixture-session") || string(body) != "{}" {
				t.Fatal("invalid access request")
			}
			return reply(200, `{"identityId":"fixture-identity","accessKeyId":"test-key","secretKey":"test-secret","sessionToken":"test-temp"}`)
		case 4, 5, 6:
			endpoint := hostsURL
			if calls == 5 {
				endpoint = accountHosts
			} else if calls == 6 {
				endpoint = remoteConsoles
			}
			if r.URL.String() != endpoint || len(body) > 0 || r.Header.Get("Cookie") != "" || !strings.HasPrefix(r.Header.Get("Authorization"), "AWS4-HMAC-SHA256 ") {
				t.Fatal("directory must use a scoped signed request")
			}
			if calls >= 5 {
				return reply(200, `{"data":[]}`)
			}
			return reply(200, hosts)
		default:
			t.Fatal("unexpected call")
			return nil
		}
	}))
	ctx := context.Background()
	if err := a.login(ctx, "a@example.org", "fixture-not-real"); err != errChallenge {
		t.Fatal(err)
	}
	if _, err := a.list(ctx); err != errSession {
		t.Fatal("unauthenticated directory request")
	}
	if a.verify(ctx, "12 456") != errCode || calls != 1 {
		t.Fatal("invalid local code should not be sent")
	}
	if err := a.verify(ctx, "012345"); err != nil {
		t.Fatal(err)
	}
	if a.pending != nil {
		t.Fatal("login remained pending")
	}
	rows, err := a.list(ctx)
	if err != nil || len(rows) != 2 || rows[0].ID == rows[1].ID || rows[0].Name != rows[1].Name || !rows[0].Online || rows[1].Online {
		t.Fatalf("directory mismatch %v %v", rows, err)
	}
	if calls != 6 {
		t.Fatal(calls)
	}
	a.close()
	if _, err := a.list(ctx); err != errSession || calls != 6 {
		t.Fatal("signed out account reused")
	}
}

func TestMFAChallengeCookieOnUnauthorizedResponse(t *testing.T) {
	a := newAccount(responder(func(r *http.Request) *http.Response {
		res := reply(401, "{}")
		res.Header.Set("Set-Cookie", "UBIC_2FA=fixture; Secure; HttpOnly; Path=/")
		return res
	}))
	ctx := context.Background()
	if err := a.login(ctx, "example", "dummy"); err != errChallenge {
		t.Fatal("server supplied a challenge", err)
	}
	a.close()
	second := newAccount(responder(func(r *http.Request) *http.Response {
		return reply(401, "{}")
	}))
	if err := second.login(ctx, "example", "dummy"); err != errLogin || second.pending != nil {
		t.Fatal("failed sign-in with no challenge must not prompt for MFA", err)
	}
}

func TestPushAndCancelledChallenge(t *testing.T) {
	i := 0
	a := newAccount(responder(func(r *http.Request) *http.Response {
		i++
		if i == 1 {
			return reply(499, "{}")
		}
		if r.URL.String() != pushURL || r.Method != "GET" || r.Body != nil {
			t.Fatal("push can only check the pending challenge")
		}
		return signedIn()
	}))
	ctx := context.Background()
	if a.login(ctx, "ui-account", "fixture") != errChallenge {
		t.Fatal("missing challenge")
	}
	if a.push(ctx) != nil || a.pending != nil || i != 2 {
		t.Fatal("push failed")
	}
	if a.push(ctx) != errSession || i != 2 {
		t.Fatal("duplicate push")
	}
	a.close()
	a = newAccount(responder(func(r *http.Request) *http.Response { return reply(499, "{}") }))
	if a.login(ctx, "ui-account", "fixture") != errChallenge {
		t.Fatal("missing challenge")
	}
	a.pending.until = time.Now().Add(-time.Second)
	if a.verify(ctx, "123456") != errSession || a.pending != nil {
		t.Fatal("challenge survived timeout")
	}
}

func TestRejectUntrustedLoginOutcomes(t *testing.T) {
	for code, want := range map[int]error{302: errLogin, 403: errLogin, 429: errLimit, 200: errLogin, 500: errService} {
		calls := 0
		a := newAccount(responder(func(r *http.Request) *http.Response {
			calls++
			v := reply(code, `{"error":"untrusted private text"}`)
			v.Header.Set("Location", "https://example.invalid/other")
			return v
		}))
		if err := a.login(context.Background(), "a", "fixture"); err != want || calls != 1 || a.pending != nil {
			t.Fatalf("HTTP %d returned %v", code, err)
		}
	}
}

func TestRoutesOnlyIncludeSelectedNonoverlappingPrivateSiteNetworks(t *testing.T) {
	home := []netip.Prefix{netip.MustParsePrefix("192.168.4.0/24")}
	site := site{ID: "id", Name: "Office", Online: true, Routes: []string{"10.0.0.0/24", "172.16.0.0/20", "192.168.4.0/23"}}
	check := func(want []string, valid bool) {
		got, err := chooseRoutes(site, want, home)
		if (err == nil) != valid || valid && !slices.Equal(got, want) {
			t.Errorf("routes %v returned %v %v", want, got, err)
		}
	}
	check([]string{"10.0.0.0/24"}, true)
	check(site.Routes[:2], true)
	for _, bad := range [][]string{nil, {"0.0.0.0/0"}, {"::/0"}, {"10.0.0.0/8"}, {"192.168.4.0/23"}, {"224.0.0.0/24"}, {"10.0.0.0/24", "10.0.0.0/24"}} {
		check(bad, false)
	}
	site.Online = false
	check([]string{"10.0.0.0/24"}, false)
}
