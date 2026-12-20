package main

import (
	"context"
	"crypto/sha512"
	"encoding/base64"
	"encoding/json"
	"errors"
	"net/url"
	"regexp"
	"strings"

	"golang.org/x/crypto/scrypt"
)

var errInvite = errors.New("invite")
var errRejected = errors.New("invite_rejected")
var invitePath = regexp.MustCompile(`^/[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}/?$`)

func inviteID(raw string) (string, error) {
	u, err := url.Parse(strings.TrimSpace(raw))
	if err != nil || len(raw) > 4096 || u.Scheme != "https" || u.User != nil || !strings.EqualFold(u.Host, "teleport.ui.link") || u.RawPath != "" || !invitePath.MatchString(u.Path) {
		return "", errInvite
	}
	return strings.ToLower(strings.Trim(u.Path, "/")), nil
}

// Teleport invitation protocol, interoperable with github.com/jakobhviid/tern.
// Only the canonical UUID goes to the fixed broker. Never follow a pasted URL.
func inviteToken(id string) (string, error) {
	const salt = "52D1FCE0AE4E5E5C8EF15BAE64A0FA570257BD6F48C7F9CD3FC82A26DB5E2976496A27971D7C23C6E6628E712C4E944BBD6DB79AACBA2369D31EB6438AD422FA"
	key, err := scrypt.Key([]byte(id), []byte(salt), 16384, 8, 1, 64)
	if err != nil {
		return "", errInvite
	}
	digest := sha512.Sum512(key)
	clear(key)
	return base64.RawURLEncoding.EncodeToString(digest[:]), nil
}
func validPair(g accessGrant) bool {
	for _, v := range []string{g.Secret, g.Token} {
		if len(v) == 0 || len(v) > 1024 || strings.IndexFunc(v, func(r rune) bool { return r < 33 || r > 126 }) >= 0 {
			return false
		}
	}
	return true
}
func (a *account) pair(ctx context.Context, raw string, who identity) (accessGrant, error) {
	id, err := inviteID(raw)
	if err != nil {
		return accessGrant{}, err
	}
	token, err := inviteToken(id)
	if err != nil {
		return accessGrant{}, err
	}
	var result accessGrant
	err = a.rpc(ctx, grant{invited: true}, accessGrant{Secret: id, Token: token}, map[string]any{"request_type": "REQUEST_ACCESS", "client_id": who.ID, "client_name": who.Name}, &result)
	if err != nil {
		return accessGrant{}, err
	}
	if !validPair(result) {
		return accessGrant{}, errProtocol
	}
	return result, nil
}
func (s *supervisor) accept(ctx context.Context, cmd command) response {
	if s.account.active || s.account.pending != nil || s.worker != nil || s.pairing != nil {
		return response{State: "busy", Error: errBusy.Error()}
	}
	var paired accessGrant
	var err error
	if cmd.Op == "pair" {
		paired, err = s.account.pair(ctx, cmd.Links, deviceIdentity())
	} else if json.Unmarshal([]byte(cmd.Key), &paired) != nil || !validPair(paired) {
		err = errInvite
	}
	if err != nil {
		return response{State: "signed_out", Error: err.Error()}
	}
	s.pairing = &paired
	b, _ := json.Marshal(paired)
	defer clear(b)
	return response{State: "paired", Pairing: string(b)}
}
