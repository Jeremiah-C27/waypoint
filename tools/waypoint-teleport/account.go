// Waypoint uses a fresh, in-memory UI Account sign-in. Neither the desktop
// process nor the adapter worker receives the cookie jar or cloud credentials.
package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/http/cookiejar"
	"net/url"
	"strings"
	"time"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/aws/signer/v4"
	"golang.org/x/net/publicsuffix"
)

// Only these origins participate in sign-in. No user-provided endpoints,
// redirects, persisted cookies or environment-based cloud credentials.
const (
	loginURL     = "https://sso.ui.com/api/sso/v1/login"
	pushURL      = "https://sso.ui.com/api/sso/v1/user/self/mfa/push/poll-login"
	cloudURL     = "https://cloudaccess.svc.ui.com"
	accessURL    = cloudURL + "/create-credentials"
	hostsURL     = cloudURL + "/network-cloud/v2/sd-wan/hosts?withVpnConf=true"
	region       = "us-west-2"
	mqttHost     = "a1ewuiz2p7wdvw-ats.iot.us-west-2.amazonaws.com"
	challengeTTL = 2 * time.Minute
)

var (
	errLogin              = errors.New("login")
	errSession            = errors.New("expired")
	errChallenge          = errors.New("challenge")
	errCode               = errors.New("code")
	errPush               = errors.New("push")
	errLimit              = errors.New("limited")
	errService            = errors.New("service")
	errDirectory          = errors.New("directory")
	errInvalid            = errors.New("invalid")
	errOffline            = errors.New("offline")
	errRoute              = errors.New("routes")
	errConflict           = errors.New("overlap")
	errChanged            = errors.New("changed")
	errAccess             = errors.New("access")
	errSignaling          = errors.New("signaling")
	errNat                = errors.New("nat")
	errProtocol           = errors.New("protocol")
	errApproval           = errors.New("approval")
	errAdapter            = errors.New("adapter")
	errDriver             = errors.New("driver")
	errHandshake          = errors.New("handshake")
	errHandshakeReplyOnly = errors.New("handshake_reply_only")
	errHandshakeChanged   = errors.New("handshake_changed_endpoint")
	errDropped            = errors.New("dropped")
	errBusy               = errors.New("busy")
)

type challenge struct {
	user     string
	password []byte
	until    time.Time
}

type account struct {
	bookmarkStore func(string, string, []bookmark) ([]bookmark, error)
	background    bool
	inventoryState
	automatic []site
	managed   []site
	links     []site
	auth      *http.Client
	api       *http.Client
	pending   *challenge
	active    bool
}

func newAccount(transport http.RoundTripper) *account {
	noRedirect := func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }
	api := http.Client{Transport: transport, CheckRedirect: noRedirect, Timeout: 20 * time.Second}
	auth := api
	auth.Jar, _ = cookiejar.New(&cookiejar.Options{PublicSuffixList: publicsuffix.List})
	return &account{auth: &auth, api: &api}
}

func (a *account) forgetChallenge() {
	if a.pending != nil {
		clear(a.pending.password)
		a.pending = nil
	}
}

func (a *account) close() {
	a.inventoryState.close()
	a.automatic, a.managed, a.links = nil, nil, nil
	a.forgetChallenge()
	a.active = false
	a.auth.Jar, _ = cookiejar.New(&cookiejar.Options{PublicSuffixList: publicsuffix.List})
}

func (a *account) hasCookie(origin, name string) bool {
	endpoint, _ := url.Parse(origin)
	for _, c := range a.auth.Jar.Cookies(endpoint) {
		if c.Name == name && c.Value != "" {
			return true
		}
	}
	return false
}

func (a *account) loggedIn() bool {
	return a.hasCookie(accessURL, "UBIC_AUTH")
}

type grant struct {
	invited  bool
	identity string
	keys     aws.Credentials
}

func send(ctx context.Context, c *http.Client, url string, body any, creds *grant) (int, []byte, error) {
	var data []byte
	var input io.Reader
	method := "GET"
	if body != nil {
		var err error
		data, err = json.Marshal(body)
		if err != nil {
			return 0, nil, errInvalid
		}
		defer clear(data)
		input = bytes.NewReader(data)
		method = "POST"
	}
	req, err := http.NewRequestWithContext(ctx, method, url, input)
	if err != nil {
		return 0, nil, errInvalid
	}
	req.Header.Set("Accept", "application/json")
	req.Header.Set("User-Agent", "Waypoint/0.2")
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if creds != nil {
		digest := sha256.Sum256(data)
		if v4.NewSigner().SignHTTP(ctx, creds.keys, req, hex.EncodeToString(digest[:]), "execute-api", region, time.Now().UTC()) != nil {
			return 0, nil, errService
		}
	}
	resp, err := c.Do(req)
	if err != nil {
		return 0, nil, errService
	}
	defer resp.Body.Close()
	if resp.StatusCode == http.StatusTooManyRequests {
		return 0, nil, errLimit
	}
	if resp.StatusCode >= 500 {
		return 0, nil, errService
	}
	limit := int64(1 << 20)
	if req.URL.Host == "cloudaccess.svc.ui.com" && (req.URL.Path == "/network-cloud/v2/sd-wan/hosts" || req.URL.Path == "/api/v1/hosts" || req.URL.Path == "/devices") {
		limit = 16 << 20
	}
	result, err := io.ReadAll(io.LimitReader(resp.Body, limit+1))
	if err != nil || int64(len(result)) > limit {
		return 0, nil, errService
	}
	return resp.StatusCode, result, nil
}

func (a *account) login(ctx context.Context, user, password string) error {
	a.close()
	user = strings.TrimSpace(user)
	if user == "" || password == "" || len(user) > 320 || len(password) > 4096 {
		return errLogin
	}
	code, data, err := send(ctx, a.auth, loginURL, map[string]string{"user": user, "password": password}, nil)
	if err != nil {
		return err
	}
	defer clear(data)
	if code == 200 && a.loggedIn() {
		a.active = true
		return nil
	}
	marker := strings.ToLower(string(data))
	if code == 499 || (code == 401 || code == 403 || code == 400) &&
		(a.hasCookie(loginURL, "UBIC_2FA") || strings.Contains(marker, "2fa") || strings.Contains(marker, "mfa") || strings.Contains(marker, "two_factor")) {
		a.pending = &challenge{user, []byte(password), time.Now().Add(challengeTTL)}
		return errChallenge
	}
	a.close()
	return errLogin
}

func (a *account) challenged() bool {
	if a.pending != nil && time.Now().Before(a.pending.until) {
		return true
	}
	a.forgetChallenge()
	return false
}

func (a *account) verify(ctx context.Context, token string) error {
	if !a.challenged() {
		return errSession
	}
	if len(token) != 6 || strings.Trim(token, "0123456789") != "" {
		return errCode
	}
	defer a.forgetChallenge()
	code, data, err := send(ctx, a.auth, loginURL, map[string]string{"user": a.pending.user, "password": string(a.pending.password), "token": token}, nil)
	clear(data)
	if err != nil {
		return err
	}
	if code != 200 || !a.loggedIn() {
		return errCode
	}
	a.active = true
	return nil
}

func pause(ctx context.Context, d time.Duration) bool {
	timer := time.NewTimer(d)
	defer timer.Stop()
	select {
	case <-ctx.Done():
		return false
	case <-timer.C:
		return true
	}
}

func (a *account) push(ctx context.Context) error {
	if !a.challenged() {
		return errSession
	}
	until := a.pending.until
	a.forgetChallenge()
	ctx, cancel := context.WithDeadline(ctx, until)
	defer cancel()
	// Poll only the approval already requested by the interactive login.
	for ctx.Err() == nil {
		status, data, err := send(ctx, a.auth, pushURL, nil, nil)
		clear(data)
		if ctx.Err() != nil {
			break
		}
		if err != nil {
			return err
		}
		if status == 200 && a.loggedIn() {
			a.active = true
			return nil
		}
		if status != 200 && status != 202 && status != 204 && status != 404 && status != 499 {
			return errPush
		}
		if !pause(ctx, 2*time.Second) {
			break
		}
	}
	return errPush
}

func (a *account) signedIn() bool {
	if a.active && !a.loggedIn() {
		a.close()
	}
	return a.active
}

func (a *account) credentials(ctx context.Context) (grant, error) {
	if !a.signedIn() {
		return grant{}, errSession
	}
	code, data, err := send(ctx, a.auth, accessURL, struct{}{}, nil)
	if err != nil {
		return grant{}, err
	}
	defer clear(data)
	if code == 401 || code == 403 {
		a.close()
		return grant{}, errSession
	}
	var r struct{ IdentityID, AccessKeyID, SecretKey, SessionToken string }
	if code != 200 || json.Unmarshal(data, &r) != nil || !identifier(r.IdentityID) || r.AccessKeyID == "" || r.SecretKey == "" || r.SessionToken == "" {
		return grant{}, errDirectory
	}
	tag := sha256.Sum256([]byte("Waypoint/UniFi/v1\x00" + r.IdentityID))
	subject := hex.EncodeToString(tag[:])
	if a.subject != "" && a.subject != subject {
		a.close()
		return grant{}, errSession
	}
	a.subject = subject
	return grant{identity: r.IdentityID, keys: aws.Credentials{AccessKeyID: r.AccessKeyID, SecretAccessKey: r.SecretKey, SessionToken: r.SessionToken}}, nil
}
