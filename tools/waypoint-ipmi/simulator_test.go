package main

import (
	"bytes"
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"net"
	"strings"
	"testing"

	"github.com/bougou/go-ipmi/pkg/bmc"
	"github.com/bougou/go-ipmi/pkg/hal/mock"
	"github.com/bougou/go-ipmi/pkg/server"
	"github.com/bougou/go-ipmi/pkg/transport/udp"
	"github.com/bougou/go-ipmi/pkg/types"
)

// A process-local simulated chassis. Its transport is bound only to loopback.
func controller(t *testing.T, suite types.CipherSuiteID) request {
	t.Helper()
	q := valid()
	guid, err := hex.DecodeString(testID)
	if err != nil {
		t.Fatal(err)
	}
	device := bmc.New(bmc.DeviceInfo{DeviceID: 32, IPMIVersion: 0x20, FirmwareMajor: 3, AdditionalDeviceSupport: 0x39},
		[16]byte(guid), mock.New(), bmc.WithCipherSuites([]types.CipherSuiteID{suite}))
	account, err := device.Users.Add(2, q.User)
	if err != nil {
		t.Fatal(err)
	}
	account.SetPassword([]byte(q.Password))
	account.Enabled = true
	account.ChannelAccess[1] = bmc.UserChannelAccess{Enabled: true, MaxPrivilege: bmc.PrivilegeLevelOperator}
	conn, err := net.ListenUDP("udp4", &net.UDPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	srv := server.NewServer(device, udp.Wrap(conn))
	done := make(chan struct{})
	go func() {
		defer close(done)
		_ = srv.Serve(ctx)
	}()
	t.Cleanup(func() { cancel(); _ = conn.Close(); <-done })
	q.Address = "127.0.0.1"
	q.Port = uint16(conn.LocalAddr().(*net.UDPAddr).Port)
	q.Cipher = uint8(suite)
	return q
}

func exchange(t *testing.T, q request, commit bool) reply {
	t.Helper()
	var in, out bytes.Buffer
	if err := json.NewEncoder(&in).Encode(q); err != nil {
		t.Fatal(err)
	}
	if commit {
		in.WriteString("commit\n")
	}
	run(&in, &out)
	if strings.Contains(out.String(), q.Password) {
		t.Fatal("unexpected password in response")
	}
	dec := json.NewDecoder(&out)
	var r reply
	if err := dec.Decode(&r); err != nil {
		t.Fatal(err)
	}
	if !q.writes() && r.Error == "" && r.View != q.Op {
		t.Fatalf("response for wrong operation: %q", r.View)
	}
	if r.Error == "" && q.writes() {
		if err := dec.Decode(&r); err != nil {
			t.Fatal(err)
		}
	}
	return r
}

func TestSuite17ControllerAndPowerChecks(t *testing.T) {
	q := controller(t, types.CipherSuiteID17)
	before := exchange(t, q, false)
	if before.Summary == nil || before.Summary.ID != testID {
		t.Fatalf("cannot read simulated chassis: %s, %+v", before.Error, before.Summary)
	}
	op := q
	op.Op = "on"
	if before.Summary.On {
		op.Op = "off"
	}
	op.ExpectOn = &before.Summary.On
	op.ExpectID = "10112233445566778899aabbccddeeff"
	if r := exchange(t, op, true); r.Error != "changed" {
		t.Fatalf("controller mismatch: %+v", r)
	}
	op.ExpectID = testID
	if r := exchange(t, op, false); r.Error != "cancelled" {
		t.Fatalf("control without approval: %+v", r)
	}
	if r := exchange(t, q, false); r.Summary == nil || r.Summary.On != before.Summary.On {
		t.Fatal("unconfirmed operation changed power")
	}
	if r := exchange(t, op, true); !r.Accepted {
		t.Fatalf("confirmed request: %+v", r)
	}
	if r := exchange(t, q, false); r.Summary == nil || r.Summary.On == before.Summary.On {
		t.Fatalf("power did not change: %+v", r)
	}
	if r := exchange(t, op, true); r.Error != "changed" {
		t.Fatalf("stale request allowed: %+v", r)
	}
}

func TestSuite17NeverFallsBack(t *testing.T) {
	q := controller(t, types.CipherSuiteID3)
	q.Cipher = 17
	if r := exchange(t, q, false); r.Error == "" || r.Summary != nil {
		t.Fatal("unexpected session with an unavailable suite")
	}
	q.Cipher = 3
	if r := exchange(t, q, false); r.Summary == nil || r.Summary.ID != testID {
		t.Fatalf("suite 3 failed: %s", r.Error)
	}
}

func TestUsefulErrorsWithoutEchoingControllerOutput(t *testing.T) {
	for text, want := range map[string]string{
		"RMCP+ Open Session failed with cipher suite id (17), err: unpacked data is too short": "cipher",
		"RMCP+ Open Session failed with cipher suite id (17): connection refused":              "unreachable",
		"RAKP authentication code error":                                                       "authentication",
		"command failed due to insufficient privilege":                                         "permission",
		"RMCP+ Open Session failed, timeout":                                                   "timeout",
	} {
		if got := problem(errors.New(text)); got != want {
			t.Errorf("expected %s, got %s", want, got)
		}
	}
}
