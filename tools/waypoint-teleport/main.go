// Waypoint's interactive Teleport client. The UI owns this process and
// communicates with it over private stdin/stdout pipes, never a local port.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

type command struct {
	BookmarkOK bool       `json:"bookmark_ok,omitempty"`
	Bookmarks  []bookmark `json:"bookmarks,omitempty"`
	Remember   bool       `json:"remember,omitempty"`
	Op         string     `json:"op"`
	User       string     `json:"user"`
	Password   string     `json:"password"`
	Code       string     `json:"code"`
	ID         string     `json:"id"`
	Slot       int        `json:"slot,omitempty"`
	Key        string     `json:"key,omitempty"`
	Links      string     `json:"links,omitempty"`
	Address    string     `json:"address,omitempty"`
	Routes     []string   `json:"routes"`
}
type response struct {
	Pairing   string             `json:"pairing,omitempty"`
	Console   *consoleResult     `json:"console,omitempty"`
	Snapshot  *inventorySnapshot `json:"snapshot,omitempty"`
	WireGuard *handshakeReport   `json:"wireguard,omitempty"`
	Inventory *inventoryReport   `json:"inventory,omitempty"`
	Switch    *switchSnapshot    `json:"switch,omitempty"`
	State     string             `json:"state"`
	Stage     string             `json:"stage,omitempty"`
	Error     string             `json:"error,omitempty"`
	Sites     []site             `json:"sites,omitempty"`
	ID        string             `json:"id,omitempty"`
	Link      *linkInfo          `json:"link,omitempty"`
}

type supervisor struct {
	pairing  *accessGrant
	account  *account
	sites    []site
	worker   *worker
	activeID string
	progress func(string)
}

// A stable, non-secret device identifier avoids registering a new Teleport
// client on every launch. It contains no account or machine identifiers.
func deviceIdentity() identity {
	id := strings.ToUpper(uuid())
	if base, err := os.UserConfigDir(); err == nil {
		dir := filepath.Join(base, "Waypoint")
		if os.MkdirAll(dir, 0700) == nil {
			path := filepath.Join(dir, "teleport-device-id")
			if f, err := os.OpenFile(path, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600); err == nil {
				f.WriteString(id)
				f.Close()
			} else if info, err := os.Lstat(path); err == nil && info.Mode().IsRegular() && info.Size() == 36 {
				if data, err := os.ReadFile(path); err == nil && len(data) == 36 && identifier(string(data)) {
					id = string(data)
				}
			}
		}
	}
	return identity{id, "Waypoint-" + id[:8]}
}

func (s *supervisor) stage(name string) {
	if s.progress != nil {
		s.progress(name)
	}
}

func (s *supervisor) closeWorker() error {
	if s.worker == nil {
		return nil
	}
	w := s.worker
	s.worker = nil
	s.activeID = ""
	if !w.close() {
		return errCleanup
	}
	return nil
}

func (s *supervisor) disconnect(ctx context.Context) error {
	if s.worker == nil {
		return errDropped
	}
	// An explicit Disconnect should only report success after the adapter
	// has been released and the worker has exited. EOF is still the fallback.
	_, err := s.worker.exchange(ctx, adapterCommand{Op: "disconnect"}, "closed", 8*time.Second)
	if s.closeWorker() != nil || err != nil {
		return errCleanup
	}
	return nil
}

func (s *supervisor) logout() error {
	s.pairing = nil
	s.sites = nil
	s.account.close()
	return s.closeWorker()
}

func (s *supervisor) connect(ctx context.Context, id string, wanted []string) (*linkInfo, error) {
	index := slices.IndexFunc(s.sites, func(r site) bool { return r.ID == id })
	if index < 0 {
		return nil, errChanged
	}
	selected := s.sites[index]
	if _, err := chooseRoutes(selected, wanted, nil); err != nil {
		return nil, err
	}
	s.stage("checking")
	g, err := s.account.credentials(ctx)
	if err != nil {
		return nil, err
	}
	if selected.CanLoadLANs && len(selected.Routes) > 0 {
		if err := s.networks(ctx, id); err != nil {
			return nil, err
		}
	}
	if selected.Source == "account" || selected.resolvedFromAccount {
		s.account.refreshConsoles(ctx, g)
	}
	rows, err := s.account.directory(ctx, g)
	if err != nil {
		return nil, err
	}
	s.sites = rows
	fresh := slices.IndexFunc(rows, func(r site) bool { return r.ID == selected.ID })
	if fresh < 0 || rows[fresh].Host != selected.Host || rows[fresh].Reference != selected.Reference ||
		rows[fresh].Source != selected.Source || rows[fresh].databaseID != selected.databaseID ||
		rows[fresh].AccountNetworks != selected.AccountNetworks ||
		rows[fresh].CanLoadLANs != selected.CanLoadLANs || rows[fresh].slot != selected.slot ||
		rows[fresh].Name != selected.Name || !slices.Equal(selected.Routes, rows[fresh].Routes) {
		return nil, errChanged
	}
	home, err := localState()
	if err != nil {
		return nil, err
	}
	routes, err := chooseRoutes(rows[fresh], wanted, home)
	if err != nil {
		return nil, err
	}

	return s.establish(ctx, id, routes, g, rows[fresh])
}
func (s *supervisor) establish(ctx context.Context, id string, routes []string, g grant, target site) (*linkInfo, error) {
	s.stage("approval")
	w, err := startWorker(ctx)
	if err != nil {
		return nil, err
	}
	defer func() {
		if s.worker != w {
			w.close()
		}
	}()
	if ctx.Err() != nil {
		return nil, errDropped
	}

	who := deviceIdentity()
	s.stage("gateway")
	var access accessGrant
	if g.invited {
		access = *s.pairing
	} else {
		access, err = s.account.access(ctx, g, target, who)
	}
	if err != nil {
		return nil, err
	}
	servers, err := s.account.ice(ctx, g, access)
	if err != nil {
		return nil, err
	}
	// The privileged process only gets public STUN URLs. The cloud grant,
	// account session and TURN credentials stay in the supervisor.
	stunOnly := stunURLs(servers)
	s.stage("negotiating")
	offerReply, err := w.exchange(ctx, adapterCommand{Op: "prepare", Routes: routes, Servers: stunOnly}, "offer", 12*time.Second)
	if err != nil {
		return nil, err
	}
	if offerReply.Peer == nil {
		return nil, errProtocol
	}
	offerReply.Peer.Peers.Servers = servers
	remote, err := s.account.negotiate(ctx, g, access, who, *offerReply.Peer)
	if err != nil {
		return nil, err
	}
	s.stage("handshake")
	r, err := w.exchange(ctx, adapterCommand{Op: "connect", Remote: &remote}, "connected", 55*time.Second)
	if err != nil {
		return nil, err
	}
	if r.Link == nil || r.Link.Handshake == 0 {
		return nil, errHandshake
	}
	s.worker = w
	s.activeID = id
	return r.Link, nil
}

var errCleanup = errors.New("cleanup")

func (s *supervisor) handle(ctx context.Context, cmd command) response {
	var err error
	var link *linkInfo
	if cmd.Op == "pair" || cmd.Op == "resume" {
		return s.accept(ctx, cmd)
	}
	if s.pairing != nil && cmd.Op != "logout" && cmd.Op != "status" && cmd.Op != "disconnect" && cmd.Op != "connect" {
		return response{State: "paired", Error: errInvalid.Error()}
	}
	switch cmd.Op {
	case "switchgroups":
		if s.worker != nil || s.account.active || s.account.pending != nil {
			return response{State: "busy", Error: errBusy.Error()}
		}
		snapshot, err := s.account.switchGroups(ctx, cmd)
		if err != nil {
			return response{State: "groups", Error: err.Error()}
		}
		return response{State: "groups", Switch: snapshot}
	case "logout":
		err = s.logout()
	case "disconnect":
		err = s.disconnect(ctx)
	case "status":
		if s.worker == nil {
			err = errDropped
			break
		}
		var msg adapterReply
		msg, err = s.worker.exchange(ctx, adapterCommand{Op: "status"}, "connected", 6*time.Second)
		if err == nil && (msg.Link == nil || msg.Link.Handshake == 0) {
			err = errDropped
		}
		if err != nil {
			if s.closeWorker() != nil {
				err = errCleanup
			}
		} else {
			link = msg.Link
		}
	default:
		if s.worker != nil {
			return response{State: "busy", Error: errBusy.Error()}
		}
		switch cmd.Op {
		case "login":
			if s.account.pending != nil || s.account.active {
				err = errBusy
				break
			}
			err = s.account.login(ctx, cmd.User, cmd.Password)
		case "verify":
			err = s.account.verify(ctx, cmd.Code)
		case "push":
			err = s.account.push(ctx)
		case "reload":
			if !s.account.active {
				err = errSession
			}
		case "deletesite":
			err = s.deleteSite(cmd.ID)
		case "consolelans", "consoledevices":
			if !s.account.signedIn() {
				err = errSession
				break
			}
			result := s.consoleInventory(ctx, cmd.ID, cmd.Op == "consoledevices")
			if !s.account.active {
				err = errSession
				break
			}
			return response{State: "console_lans", Console: &result}
		case "networks":
			s.stage("networks")
			err = s.networks(ctx, cmd.ID)
		case "import", "forget", "clearlinks", "removelink":
			s.stage("inventory")
			var rows []site
			rows, err = s.account.add(ctx, cmd)
			if err == nil {
				s.sites = rows
			}
		case "connect":
			if s.pairing != nil {
				if cmd.ID != "invitation" {
					err = errChanged
					break
				}
				var homeErr error
				home, homeErr := localState()
				if homeErr != nil {
					err = homeErr
					break
				}
				if _, err = checkRoutes(cmd.Routes, home); err == nil {
					link, err = s.establish(ctx, cmd.ID, cmd.Routes, grant{invited: true}, site{})
				}
				break
			}
			if !s.account.active {
				err = errSession
				break
			}
			link, err = s.connect(ctx, cmd.ID, cmd.Routes)
		default:
			err = errInvalid
		}
		if err == nil && (cmd.Op == "login" || cmd.Op == "verify" || cmd.Op == "push" || cmd.Op == "reload") {
			s.stage("directory")
			var rows []site
			rows, err = s.account.list(ctx)
			if err == nil || rows != nil {
				s.sites = rows
			}
		}
	}
	result := response{State: "signed_out"}
	if err != nil && !errors.Is(err, errChallenge) {
		result.Error = err.Error()
		if failure, ok := err.(*handshakeFailure); ok {
			result.WireGuard = &failure.report
		}
	}
	switch {
	case link != nil:
		result.State = "connected"
		result.ID = s.activeID
		result.Link = link
	case s.pairing != nil:
		result.State = "paired"
	case s.account.active:
		result.State = "sites"
		result.Sites = s.sites
		result.Inventory = s.account.report(s.sites)
	case s.account.pending != nil:
		result.State = "mfa"
	default:
		s.sites = nil
		s.account.close()
	}
	return result
}

func serve(in, out *os.File, a *account) int {
	return serveSession(in, out, a, false)
}
func serveSession(in, out *os.File, a *account, desktop bool) int {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	enc := json.NewEncoder(out)
	session := supervisor{account: a, progress: func(stage string) {
		if enc.Encode(response{State: "progress", Stage: stage}) != nil {
			cancel()
		}
	}}
	defer session.logout()
	var watch inventoryLoop
	defer watch.stop()
	commands := messages[command](ctx, cancel, in, 512<<10)
	var pending []command
	if desktop {
		a.bookmarkStore = func(op, subject string, rows []bookmark) ([]bookmark, error) {
			request := struct {
				Op      string     `json:"bookmark_op"`
				Subject string     `json:"subject"`
				Rows    []bookmark `json:"rows"`
			}{op, subject, rows}
			if enc.Encode(request) != nil {
				cancel()
				return nil, errBookmarks
			}
			timeout := time.NewTimer(10 * time.Second)
			defer timeout.Stop()
			for {
				select {
				case cmd, ok := <-commands:
					if !ok {
						return nil, errBookmarks
					}
					if cmd.Op == "bookmark_reply" {
						if !cmd.BookmarkOK {
							return nil, errBookmarks
						}
						return cmd.Bookmarks, nil
					}
					if len(pending) >= 8 {
						cancel()
						return nil, errBookmarks
					}
					pending = append(pending, cmd)
				case <-ctx.Done():
					return nil, errBookmarks
				case <-timeout.C:
					cancel()
					return nil, errBookmarks
				}
			}
		}
	}
	for {
		next := commands
		if len(pending) > 0 {
			ready := make(chan command, 1)
			ready <- pending[0]
			next = ready
		}
		var expire <-chan time.Time
		if a.pending != nil {
			expire = time.After(time.Until(a.pending.until))
		}
		select {
		case <-ctx.Done():
			return 0
		case <-expire:
			a.close()
		case snapshot := <-watch.result:
			watch.offset = snapshot.next
			watch.stop()
			// Never let an oversized optional event tear down the tunnel pipe.
			payload, err := json.Marshal(response{State: "inventory_update", Snapshot: &snapshot})
			if err != nil || len(payload) > 14<<20 {
				if enc.Encode(response{State: "inventory_update", Error: "large"}) != nil {
					return 1
				}
			} else if _, err = out.Write(append(payload, '\n')); err != nil {
				return 1
			}
			watch.timer = time.After(5 * time.Minute)
		case <-watch.timer:
			watch.begin(ctx, &session, true)
			if watch.result != nil && enc.Encode(response{State: "inventory_refreshing"}) != nil {
				return 1
			}
		case cmd, ok := <-next:
			if len(pending) > 0 {
				pending[0] = command{}
				pending = pending[1:]
			}
			if !ok {
				return 0
			}
			if cmd.Op == "watch" || cmd.Op == "refreshinventory" {
				if !a.active || a.subject == "" {
					if enc.Encode(response{State: "inventory_update", Error: "expired"}) != nil {
						return 1
					}
					continue
				}
				watch.enabled = true
				if watch.result == nil {
					watch.begin(ctx, &session, cmd.Op == "refreshinventory")
				}
				if enc.Encode(response{State: "inventory_refreshing"}) != nil {
					return 1
				}
				continue
			}
			reply := session.handle(ctx, cmd)
			if !a.active {
				watch.stop()
				watch = inventoryLoop{}
			} else if watch.enabled && reply.State == "sites" && cmd.Op != "networks" && cmd.Op != "disconnect" && cmd.Op != "status" && cmd.Op != "connect" {
				watch.begin(ctx, &session, false)
			}
			cmd = command{}
			if enc.Encode(reply) != nil {
				return 1
			}
		}
	}
}

func main() {
	if len(os.Args) == 2 && os.Args[1] == "session" {
		os.Exit(serveSession(os.Stdin, os.Stdout, newAccount(nil), true))
	}
	if len(os.Args) >= 2 && os.Args[1] == "adapter" {
		os.Exit(elevated(os.Args[2:]))
	}
	os.Exit(2)
}
