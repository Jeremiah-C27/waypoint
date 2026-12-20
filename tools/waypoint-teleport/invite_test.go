package main

import (
	"context"
	"encoding/json"
	"net/http"
	"testing"
)

const testUUID = "00000000-0000-4000-8000-000000000000"
const testInvite = "https://teleport.ui.link/" + testUUID

func TestInvitationFormat(t *testing.T) {
	if id, err := inviteID(" " + testInvite + "?extra=discard#fragment "); err != nil || id != testUUID {
		t.Fatal("valid invitation rejected")
	}
	for _, s := range []string{"http://teleport.ui.link/" + testUUID, "https://teleport.ui.link.example.org/" + testUUID, "https://foo@teleport.ui.link/" + testUUID, testInvite + "/extra", testInvite + "%2f", testUUID, "https://teleport.ui.link/"} {
		if _, err := inviteID(s); err == nil {
			t.Fatal("unexpected invitation accepted")
		}
	}
}
func TestInvitationLifecycle(t *testing.T) {
	const vector = "uY-gn5-lU0Kkw-mEe4qIZU95wZNgLNoBVwrIKXuLdruGV1bCB18O07pnFzI-DPtNdLvBTdCRYB52fCEE6klGhQ"
	count := 0
	a := newAccount(responder(func(r *http.Request) *http.Response {
		count++
		if r.URL.Host != "cloudaccess.svc.ui.com" || r.URL.Scheme != "https" || r.Header.Get("Authorization") != "" || r.Header.Get("Cookie") != "" {
			t.Fatal("wrong transport")
		}
		token, secret, op := vector, testUUID, "REQUEST_ACCESS"
		if count >= 3 {
			token, secret, op = "paired+/=", "fixture", "GET_ICE_CONFIGURATION"
		}
		if count >= 5 {
			op = "CONNECT"
		}
		if count%2 == 1 {
			var msg struct {
				Token   string
				Payload map[string]any
			}
			if r.Method != "POST" || r.URL.Path != "/teleport/" || r.URL.RawQuery != "" || json.NewDecoder(r.Body).Decode(&msg) != nil || msg.Token != token || msg.Payload["secret"] != secret || msg.Payload["request_type"] != op {
				t.Fatal("bad request", count)
			}
			return reply(200, `{"teleportRequestId":"request-1"}`)
		}
		if r.Method != "GET" || r.URL.Path != "/teleport/request-1" || r.URL.Query().Get("token") != token {
			t.Fatal("bad poll", count)
		}
		switch count {
		case 2:
			return reply(200, `{"response_type":"ACCESS_GRANTED","token":"paired+/=","secret":"fixture"}`)
		case 4:
			return reply(200, `{"response_type":"ICE_CONFIGURATION","ice_configuration":[]}`)
		case 6:
			return reply(200, `{"response_type":"CONNECT_RESPONSE","client_ip":"10.0.0.1","server_info":{"wg_pub_key":"fixture","peer_desc":{"candidates":[{"type":"host","addr":"192.0.2.1:1"}]}}}`)
		}
		t.Fatal("unexpected request")
		return nil
	}))
	ctx := context.Background()
	s := supervisor{account: a}
	paired := s.handle(ctx, command{Op: "pair", Links: testInvite})
	if paired.State != "paired" || paired.Pairing == "" || a.active || s.worker != nil {
		t.Fatal("unexpected pairing state")
	}
	if r := s.handle(ctx, command{Op: "reload"}); r.State != "paired" || r.Error == "" {
		t.Fatal("account command leaked")
	}
	if r := s.handle(ctx, command{Op: "connect", ID: "another-site"}); r.State != "paired" || r.Error == "" || s.worker != nil {
		t.Fatal("wrong site accepted")
	}
	if r := s.handle(ctx, command{Op: "logout"}); r.State != "signed_out" || s.pairing != nil {
		t.Fatal("logout")
	}
	if r := s.handle(ctx, command{Op: "resume", Key: paired.Pairing}); r.State != "paired" || count != 2 {
		t.Fatal("resume reused invitation")
	}
	if _, err := a.ice(ctx, grant{invited: true}, *s.pairing); err != nil {
		t.Fatal(err)
	}
	if _, err := a.negotiate(ctx, grant{invited: true}, *s.pairing, identity{}, offer{}); err != nil || count != 6 {
		t.Fatal("negotiation")
	}
}
func TestInvitationRejection(t *testing.T) {
	s := supervisor{account: newAccount(responder(func(*http.Request) *http.Response { return reply(410, "expired") }))}
	r := s.handle(context.Background(), command{Op: "pair", Links: testInvite})
	if r.Error != "invite_rejected" || r.Pairing != "" || s.pairing != nil || r.State != "signed_out" {
		t.Fatal("rejected invite retained")
	}
}
