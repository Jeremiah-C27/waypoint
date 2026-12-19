// Waypoint's IPMI 2.0 adapter. One bounded operation per process, using
// anonymous pipes. There are no command line options or arbitrary IPMI calls.
package main

import (
	"bufio"
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/netip"
	"os"
	"strings"
	"time"
	"unicode"

	"github.com/bougou/go-ipmi/pkg/client"
	"github.com/bougou/go-ipmi/pkg/command/chassis"
	"github.com/bougou/go-ipmi/pkg/types"
)

type request struct {
	Address  string `json:"address"`
	Port     uint16 `json:"port"`
	User     string `json:"user"`
	Password string `json:"password"`
	Cipher   uint8  `json:"cipher"`
	Op       string `json:"op"`
	ExpectID string `json:"expect_id"`
	ExpectOn *bool  `json:"expect_on"`
}

type reply struct {
	View      string      `json:"view,omitempty"`
	Error     string      `json:"error,omitempty"`
	Summary   *summary    `json:"summary,omitempty"`
	Sensors   []sensorRow `json:"sensors,omitempty"`
	Events    []eventRow  `json:"events,omitempty"`
	Inventory []field     `json:"inventory,omitempty"`
	Partial   bool        `json:"partial,omitempty"`
	Accepted  bool        `json:"accepted,omitempty"`
}

var actions = map[string]chassis.ChassisControl{
	"on":    chassis.ChassisControlPowerUp,
	"soft":  chassis.ChassisControlSoftShutdown,
	"off":   chassis.ChassisControlPowerDown,
	"reset": chassis.ChassisControlHardReset,
	"cycle": chassis.ChassisControlPowerCycle,
}

func (q request) writes() bool {
	_, ok := actions[q.Op]
	return ok || q.Op == "identify"
}
func validID(id string) bool {
	if len(id) != 32 || id == strings.Repeat("0", 32) || id == strings.Repeat("f", 32) || id != strings.ToLower(id) {
		return false
	}
	_, err := hex.DecodeString(id)
	return err == nil
}
func (q request) valid() bool {
	ip, err := netip.ParseAddr(q.Address)
	if err != nil || ip.Zone() != "" || ip.IsUnspecified() || ip.IsMulticast() || ip.Is4In6() || ip.String() == "255.255.255.255" || q.Port == 0 {
		return false
	}
	if q.Cipher != 17 && q.Cipher != 3 {
		return false
	}
	if len(q.User) == 0 || len(q.User) > 16 || len(q.Password) == 0 || len(q.Password) > 20 || strings.IndexFunc(q.User, unicode.IsControl) >= 0 || strings.IndexFunc(q.Password, unicode.IsControl) >= 0 {
		return false
	}
	if q.ExpectID != "" && !validID(q.ExpectID) {
		return false
	}
	switch q.Op {
	case "overview", "sensors", "events", "inventory":
		return q.ExpectOn == nil
	default:
		return q.writes() && q.ExpectID != "" && q.ExpectOn != nil
	}
}

// Never forward diagnostics that may contain account or device details.
func problem(err error) string {
	var n net.Error
	text := strings.ToLower(err.Error())
	switch {
	case errors.Is(err, context.DeadlineExceeded), errors.As(err, &n) && n.Timeout(), strings.Contains(text, "timeout"), strings.Contains(text, "timed out"):
		return "timeout"
	case strings.Contains(text, "privilege"), strings.Contains(text, "insufficient"), strings.Contains(text, "unauthorized role"):
		return "permission"
	case strings.Contains(text, "algorithm"), strings.Contains(text, "matching cipher"), strings.Contains(text, "cipher suite unavailable"):
		return "cipher"
	case strings.Contains(text, "rakp"), strings.Contains(text, "authentication code"), strings.Contains(text, "unauthorized user"):
		return "authentication"
	case strings.Contains(text, "unsupported"), strings.Contains(text, "invalid command"), strings.Contains(text, "not supported"):
		return "unsupported"
	case strings.Contains(text, "refused"), strings.Contains(text, "unreachable"), strings.Contains(text, "no route"):
		return "unreachable"
	case strings.Contains(text, "rmcp+ open session failed"):
		return "cipher"
	default:
		return "read"
	}
}

func guard(q request, current *summary, approve func() bool, send func() error) reply {
	if !q.valid() || !q.writes() || current == nil || current.ID != q.ExpectID || current.On != *q.ExpectOn || (q.Op != "identify" && current.On == (q.Op == "on")) {
		return reply{Error: "changed"}
	}
	if !approve() {
		return reply{Error: "cancelled"}
	}
	if err := send(); err != nil {
		// Only a definitive BMC rejection proves that a request had no effect.
		switch code := problem(err); code {
		case "permission", "unsupported":
			return reply{Error: code}
		default:
			return reply{Error: "uncertain"}
		}
	}
	return reply{Accepted: true}
}

func execute(q request, approve func() bool) reply {
	ctx, cancel := context.WithTimeout(context.Background(), 25*time.Second)
	defer cancel()
	level := types.PrivilegeLevelUser
	if q.writes() {
		level = types.PrivilegeLevelOperator
	}
	c, err := client.NewClient(q.Address, int(q.Port), q.User, q.Password)
	if err != nil {
		return reply{Error: "invalid"}
	}
	c.WithInterface(client.InterfaceLanplus).WithCipherSuiteID(types.CipherSuiteID(q.Cipher)).WithMaxPrivilegeLevel(level).WithTimeout(2200 * time.Millisecond).WithRetry(0)
	if err = c.Connect(ctx); err != nil {
		return reply{Error: problem(err)}
	}
	defer func() {
		end, stop := context.WithTimeout(context.Background(), 2*time.Second)
		defer stop()
		_ = c.Close(end)
	}()
	id := identity(ctx, c)
	if q.ExpectID != "" && id != q.ExpectID {
		return reply{Error: "changed"}
	}
	switch q.Op {
	case "overview":
		return overview(ctx, c, id)
	case "sensors":
		return sensors(ctx, c)
	case "events":
		return events(ctx, c)
	case "inventory":
		return inventory(ctx, c)
	default:
		status, err := c.GetChassisStatus(ctx)
		if err != nil {
			return reply{Error: problem(err)}
		}
		return guard(q, &summary{ID: id, On: status.PowerIsOn}, approve, func() error {
			if q.Op == "identify" {
				_, err := c.ChassisIdentify(ctx, 15, false)
				return err
			}
			_, err := c.ChassisControl(ctx, actions[q.Op])
			return err
		})
	}
}

func run(input io.Reader, output io.Writer) {
	reader := bufio.NewReaderSize(io.LimitReader(input, 4096), 4096)
	enc := json.NewEncoder(output)
	var q request
	line, err := reader.ReadBytes('\n')
	if (err != nil && err != io.EOF) || len(line) >= 4096 || json.Unmarshal(line, &q) != nil || !q.valid() {
		_ = enc.Encode(reply{Error: "invalid"})
		return
	}
	// The desktop checks its network generation once more before releasing
	// a command. Expire the preflight if the parent has stopped responding.
	approve := func() bool {
		if enc.Encode(map[string]bool{"ready": true}) != nil {
			return false
		}
		commit := make(chan bool, 1)
		go func() {
			answer, err := reader.ReadString('\n')
			commit <- err == nil && answer == "commit\n"
		}()
		select {
		case ok := <-commit:
			return ok
		case <-time.After(3 * time.Second):
			return false
		}
	}
	r := execute(q, approve)
	// Return the operation discriminator even for an empty sensor or event list.
	if r.Error == "" && !q.writes() {
		r.View = q.Op
	}
	_ = enc.Encode(r)
}

func main() { run(os.Stdin, os.Stdout) }
