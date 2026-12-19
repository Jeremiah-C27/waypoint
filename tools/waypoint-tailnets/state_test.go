package main

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"tailscale.com/ipn"
	"testing"
)

func TestStateProtection(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "tailscaled.state")
	key := make([]byte, 32)
	legacy := []byte(`{"_machinekey":"Zml4dHVyZQ=="}`)
	if err := os.WriteFile(path, legacy, 0600); err != nil {
		t.Fatal(err)
	}
	s, err := openState(dir, key)
	if err != nil {
		t.Fatal(err)
	}
	v, err := s.ReadState("_machinekey")
	if err != nil || string(v) != "fixture" {
		t.Fatal("migration failed")
	}
	raw, err := os.ReadFile(path)
	if err != nil || !bytes.HasPrefix(raw, []byte(stateHeader)) || bytes.Contains(raw, []byte("Zml4dHVyZQ==")) {
		t.Fatal("unprotected file")
	}
	if _, err = openState(dir, bytes.Repeat([]byte{1}, 32)); err == nil {
		t.Fatal("wrong key accepted")
	}
	if err = s.WriteState("_machinekey", nil); err != nil {
		t.Fatal(err)
	}
	s, err = openState(dir, key)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = s.ReadState("_machinekey"); !errors.Is(err, ipn.ErrStateNotExist) {
		t.Fatal("delete lost")
	}
	raw[len(raw)-1] ^= 1
	for _, bad := range [][]byte{raw, []byte("bad"), []byte("null")} {
		if err = os.WriteFile(path, bad, 0600); err != nil {
			t.Fatal(err)
		}
		if _, err = openState(dir, key); err == nil {
			t.Fatal("invalid state accepted")
		}
		if got, _ := os.ReadFile(path); !bytes.Equal(got, bad) {
			t.Fatal("replaced unreadable state")
		}
	}
}
