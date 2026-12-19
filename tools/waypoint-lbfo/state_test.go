package main

import (
	"crypto/sha256"
	"fmt"
	"os"
	"path/filepath"
	"testing"
)

func TestReadNetworkComponents(t *testing.T) {
	for _, tt := range []struct {
		out            string
		present, valid bool
	}{
		{"nonsense", false, false},
		{"", false, false},
		{"MS_TCPIP    IPv4\nms_lbfo2", false, true},
		{"ms_tcpip6 IPv6\r\nMS_LBFO  Name", true, true},
		{"M\x00S\x00_\x00T\x00C\x00P\x00I\x00P\x00\n\x00m\x00s\x00_\x00l\x00b\x00f\x00o\x00", true, true},
	} {
		got, err := parseComponents(tt.out)
		if (err == nil) != tt.valid || got != tt.present {
			t.Fatal(tt, got, err)
		}
	}
}

func TestRereadStagingRejectsChangedInput(t *testing.T) {
	b := []byte("fixture")
	dir := t.TempDir()
	c := component{Name: "part.cat", Size: len(b), SHA256: fmt.Sprintf("%x", sha256.Sum256(b))}
	if c.save(dir, b) != nil {
		t.Fatal("save")
	}
	if _, err := readPinned(dir, c); err != nil {
		t.Fatal(err)
	}
	for _, input := range []string{"fixturE", "fixturex", "fixture\n", ""} {
		if err := os.WriteFile(filepath.Join(dir, c.Name), []byte(input), 0600); err != nil {
			t.Fatal(err)
		}
		if _, err := readPinned(dir, c); err == nil {
			t.Fatal("accepted changed file")
		}
	}
}
