package main

import (
	"errors"
	"os"
	"path/filepath"
	"testing"
	"unsafe"
)

func TestHelperHasNoImplicitInstallOrArbitraryTargets(t *testing.T) {
	folder, err := os.MkdirTemp(t.TempDir(), "waypoint-lbfo-")
	if err != nil {
		t.Fatal(err)
	}
	if !stagingFolder(folder) {
		t.Fatal(folder)
	}
	for _, path := range []string{"", ".", `C:\windows`, `\\server\folder\waypoint-lbfo-xyz`, `C:\temp\waypoint-lbfo-a\..\other`, `C:\temp\waypoint-lbfo-x:data`, filepath.Dir(folder)} {
		if stagingFolder(path) {
			t.Fatal("accepted", path)
		}
	}
	for _, args := range [][]string{nil, {"install"}, {"prepare", "."}, {"update", folder}, {"install", folder, "-other"}, {"apply", `\\server\waypoint-lbfo-a`}} {
		if run(args) != badRequest {
			t.Fatal("accepted", args)
		}
	}
}

func TestWindowsStructures(t *testing.T) {
	if unsafe.Sizeof(catalogInfo{}) != 72 || unsafe.Sizeof(executeInfo{}) != 112 {
		t.Fatal("unexpected amd64 ABI")
	}
}

func TestWindowsTrustFailsClosed(t *testing.T) {
	// Never register a real service or catalog, even in the disposable lab.
	if admin, err := catalogAdmin(); err == nil {
		defer release.Call(uintptr(admin), 0)
		folder := t.TempDir()
		for _, c := range media.Files {
			if err := os.WriteFile(filepath.Join(folder, c.Name), []byte("unsigned fixture"), 0600); err != nil {
				t.Fatal(err)
			}
		}
		if err := verifyFiles(admin, folder); err == nil {
			t.Fatal(errors.New("accepted unsigned test data"))
		}
	}
}
