package main

import (
	"context"
	"encoding/json"
	"net/http"
	"os"
	"strings"
	"testing"
)

func TestDisconnectRequiresConfirmationFromWorker(t *testing.T) {
	// A dead process does not prove that it finished cleaning up.
	for _, state := range []string{"closed", "connected", ""} {
		r, w, err := os.Pipe()
		if err != nil {
			t.Fatal(err)
		}
		s := supervisor{account: newAccount(nil), worker: &worker{toChild: w, inbox: make(chan adapterReply, 1), done: make(chan struct{}), childEnds: func() {}}}
		s.account.active = true
		if state != "" {
			s.worker.inbox <- adapterReply{State: state}
		}
		close(s.worker.inbox)
		close(s.worker.done)
		reply := s.handle(context.Background(), command{Op: "disconnect"})
		r.Close()
		if reply.State != "sites" || s.worker != nil || (state == "closed" && reply.Error != "") || (state != "closed" && reply.Error != "cleanup") {
			t.Fatalf("worker %q resulted in %s/%s", state, reply.State, reply.Error)
		}
	}
}

func TestControlRejectsWrongIdentityAndSessionReuse(t *testing.T) {
	var calls int
	s := supervisor{account: newAccount(responder(func(r *http.Request) *http.Response {
		calls++
		switch r.URL.String() {
		case loginURL:
			return signedIn()
		case accessURL:
			return reply(200, `{"identityId":"user","accessKeyId":"fixture-key","secretKey":"fixture-cloud","sessionToken":"fixture-token"}`)
		case accountHosts:
			return reply(200, `{"data":[]}`)
		case remoteConsoles:
			return reply(200, `{"devices":[]}`)
		case hostsURL:
			if calls > 4 {
				return reply(200, `{"data":[{"hostId":"other","hostName":"Same label","connectionState":"CONNECTED"}]}`)
			}
			return reply(200, `{"data":[{"hostId":"one","hostName":"Same label","connectionState":"CONNECTED","sites":[{"networks":[{"subnet":"10.46.22.0/24","routerIp":"10.46.22.1","routingAllowed":true}]}]}]}`)
		}
		t.Fatal("a stale console was contacted")
		return nil
	}))}
	run := func(c command) response {
		r := s.handle(context.Background(), c)
		b, _ := json.Marshal(r)
		if strings.Contains(string(b), "fixture-") {
			t.Fatal("private data in response")
		}
		return r
	}
	if run(command{Op: "reload"}).State != "signed_out" || calls != 0 {
		t.Fatal("unrequested sign-in")
	}
	r := run(command{Op: "login", User: "fixture-username", Password: "fixture-password"})
	if r.State != "sites" || len(r.Sites) != 1 || r.Sites[0].ID != "one" {
		t.Fatal("sign-in failed", r)
	}
	if run(command{Op: "connect", ID: "other", Routes: []string{"10.46.22.0/24"}}).Error != "changed" || calls != 5 {
		t.Fatal("unknown console")
	}
	if run(command{Op: "connect", ID: "one", Routes: []string{"10.46.22.0/24"}}).Error != "changed" || calls != 7 {
		t.Fatal("site changed on server")
	}
	if run(command{Op: "logout"}).State != "signed_out" || s.sites != nil || s.account.active {
		t.Fatal("account not cleared")
	}
}

func TestChallengeReplacedOnlyAfterAnExplicitNewSignIn(t *testing.T) {
	var calls int
	s := supervisor{account: newAccount(responder(func(r *http.Request) *http.Response { calls++; return reply(499, "{}") }))}
	run := func(op string) response {
		return s.handle(context.Background(), command{Op: op, User: "test", Password: "sample"})
	}
	if run("login").State != "mfa" || run("login").Error != "busy" || calls != 1 {
		t.Fatal("login was silently repeated")
	}
	if run("logout").State != "signed_out" || s.account.pending != nil {
		t.Fatal("input survived sign-out")
	}
	if run("verify").State != "signed_out" || calls != 1 {
		t.Fatal("unrequested MFA submission")
	}
}
