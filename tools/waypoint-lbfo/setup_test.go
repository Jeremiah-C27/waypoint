package main

import (
	"errors"
	"slices"
	"testing"
)

type fakeHost struct {
	calls         []string
	failure       string
	cleanupFailed bool
	status        int
	after         bool
}

func (s *fakeHost) step(name string) error {
	s.calls = append(s.calls, name)
	if s.failure == name {
		return errors.New("fixture failure")
	}
	return nil
}
func (s *fakeHost) checkEmpty() error          { return s.step("preflight") }
func (s *fakeHost) verify() error              { return s.step("trust") }
func (s *fakeHost) addCatalog(index int) error { return s.step([]string{"inf-cat", "sys-cat"}[index]) }
func (s *fakeHost) copyDriver() error          { return s.step("driver") }
func (s *fakeHost) addService() error          { return s.step("service") }
func (s *fakeHost) installComponent() (int, error) {
	return s.status, s.step("bind")
}
func (s *fakeHost) verifyComponent() (bool, error) { return s.after, s.step("confirm") }
func (s *fakeHost) rollback(step string) error {
	if s.cleanupFailed {
		return errors.New("retained")
	}
	return s.step("undo-" + step)
}

func TestNoInstallOnExistingOrUntrustedSystem(t *testing.T) {
	for _, phase := range []string{"trust", "preflight"} {
		f := &fakeHost{failure: phase}
		code := install(f)
		if code == success || len(f.calls) > 2 || slices.Contains(f.calls, "inf-cat") {
			t.Fatal(phase, code, f.calls)
		}
	}
}

func TestStagingRollsBackOnlyOwnedSteps(t *testing.T) {
	for _, tt := range []struct {
		fault string
		end   []string
	}{
		{"sys-cat", []string{"undo-inf-cat"}},
		{"driver", []string{"undo-sys-cat", "undo-inf-cat"}},
		{"service", []string{"undo-driver", "undo-sys-cat", "undo-inf-cat"}},
	} {
		f := &fakeHost{failure: tt.fault}
		code := install(f)
		if code == success || !slices.Equal(f.calls[len(f.calls)-len(tt.end):], tt.end) {
			t.Fatal(tt.fault, code, f.calls)
		}
	}
	f := &fakeHost{failure: "service", cleanupFailed: true}
	if install(f) != incomplete {
		t.Fatal("rollback failure must be visible")
	}
}

func TestNetworkComponentInstalledExactlyOnceAndRechecked(t *testing.T) {
	for _, tt := range []struct {
		status  int
		after   bool
		failure string
		want    int
	}{
		{0, true, "", success},
		{3010, false, "", restart},
		{0, false, "", unconfirmed},
		{5, true, "", unconfirmed},
		{5, false, "", 0x5a000005},
		{0x800f022f, false, "", 0x5a0f022f},
		{0xe0000247, false, "", 0x5ae00247},
		{0x80070005, true, "", unconfirmed},
		{0xffffffff, false, "", 0x5affffff},
		{0x0004a020, false, "", restart},
		{0xc0000005, false, "", unconfirmed},
		{0, false, "confirm", unconfirmed},
		{0, false, "bind", unconfirmed},
	} {
		f := &fakeHost{status: tt.status, after: tt.after, failure: tt.failure}
		got := install(f)
		if got != tt.want {
			t.Fatalf("%+v = %v, calls %v", tt, got, f.calls)
		}
		n := 0
		for _, op := range f.calls {
			if op == "bind" {
				n++
			}
		}
		if n != 1 {
			t.Fatal(f.calls)
		}
		rolledBack := tt.want == rejected || tt.want>>24 == 0x5a
		if rolledBack && !slices.Contains(f.calls, "undo-service") {
			t.Fatal("left a rejected service behind")
		}
		if !rolledBack && slices.Contains(f.calls, "undo-service") {
			t.Fatal("unloaded a possibly registered service")
		}
	}
}

func TestOnlyCarryOneUnambiguousNativeError(t *testing.T) {
	for _, v := range []struct {
		exit    int
		message string
		want    int
	}{
		{1, "Install failed. Error code: 0x800F022F.", 0x800f022f},
		{1, "0\x00x\x008\x000\x000\x007\x000\x000\x000\x005\x00", 0x80070005},
		{0xffffffff, "error 0xe0000247 and 0xe0000247", 0xe0000247},
		{0, "warning: 0x800f022f", 0},
		{3010, "warning: 0x800f022f", 3010},
		{0x80070005, "failure 0x800f0247", 0x80070005},
		{1, "two failures 0x800f022f 0x80070005", 1},
		{1, "0x00000000 0x0004a020 0x800f022fa", 1},
	} {
		if got := netcfgResult(v.exit, []byte(v.message)); got != v.want {
			t.Errorf("got %#x want %#x", got, v.want)
		}
	}
	f := &fakeHost{status: 0x80070005, cleanupFailed: true}
	if install(f) != incomplete {
		t.Fatal("failed cleanup must take precedence over the Windows code")
	}
}
