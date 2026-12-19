package main

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"unsafe"

	"golang.org/x/sys/windows"
)

// The embedded SHA-256 values pin the exact original Microsoft files. Also
// require Windows to validate the catalogs and their member signatures using
// the machine's own trust policy, both before review and after elevation.
var (
	wintrust   = windows.NewLazySystemDLL("wintrust.dll")
	acquire    = wintrust.NewProc("CryptCATAdminAcquireContext2")
	release    = wintrust.NewProc("CryptCATAdminReleaseContext")
	calcHash   = wintrust.NewProc("CryptCATAdminCalcHashFromFileHandle2")
	addCat     = wintrust.NewProc("CryptCATAdminAddCatalog")
	releaseCat = wintrust.NewProc("CryptCATAdminReleaseCatalogContext")
	removeCat  = wintrust.NewProc("CryptCATAdminRemoveCatalog")
	errTrust   = errors.New("Windows did not validate a catalog or its member")
)

// WINTRUST_CATALOG_INFO from wintrust.h (Windows 8 and later).
type catalogInfo struct {
	size, version        uint32
	catalog, tag, member *uint16
	file                 windows.Handle
	hash                 *byte
	hashLen              uint32
	context              uintptr
	admin                windows.Handle
}

func verifyTrust(kind uint32, info unsafe.Pointer) error {
	data := windows.WinTrustData{
		UIChoice:                        windows.WTD_UI_NONE,
		RevocationChecks:                windows.WTD_REVOKE_WHOLECHAIN,
		ProvFlags:                       windows.WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
		UnionChoice:                     kind,
		FileOrCatalogOrBlobOrSgnrOrCert: info,
		StateAction:                     windows.WTD_STATEACTION_VERIFY,
	}
	data.Size = uint32(unsafe.Sizeof(data))
	err := windows.WinVerifyTrustEx(windows.InvalidHWND, &windows.WINTRUST_ACTION_GENERIC_VERIFY_V2, &data)
	data.StateAction = windows.WTD_STATEACTION_CLOSE
	closeErr := windows.WinVerifyTrustEx(windows.InvalidHWND, &windows.WINTRUST_ACTION_GENERIC_VERIFY_V2, &data)
	return errors.Join(err, closeErr)
}

func catalogAdmin() (windows.Handle, error) {
	for _, proc := range []*windows.LazyProc{acquire, release, calcHash, addCat, releaseCat, removeCat} {
		if err := proc.Find(); err != nil {
			return 0, err
		}
	}
	var ctx windows.Handle
	alg := windows.StringToUTF16Ptr("SHA256")
	ok, _, _ := acquire.Call(uintptr(unsafe.Pointer(&ctx)), 0, uintptr(unsafe.Pointer(alg)), 0, 0)
	if ok == 0 || ctx == 0 {
		return 0, errTrust
	}
	return ctx, nil
}

func verifyPair(ctx windows.Handle, catalog, member string) error {
	cat, err := windows.UTF16PtrFromString(catalog)
	if err != nil {
		return err
	}
	fi := windows.WinTrustFileInfo{FilePath: cat}
	fi.Size = uint32(unsafe.Sizeof(fi))
	if err := verifyTrust(windows.WTD_CHOICE_FILE, unsafe.Pointer(&fi)); err != nil {
		return err
	}
	path, err := windows.UTF16PtrFromString(member)
	if err != nil {
		return err
	}
	f, err := os.Open(member)
	if err != nil {
		return err
	}
	defer f.Close()
	// CryptCATAdmin computes the SIP (Authenticode) member digest of a
	// PE driver. Its plain file hash cannot be used as a catalog tag.
	var hash [32]byte
	n := uint32(len(hash))
	ok, _, _ := calcHash.Call(uintptr(ctx), f.Fd(), uintptr(unsafe.Pointer(&n)), uintptr(unsafe.Pointer(&hash[0])), 0)
	if ok == 0 || n != 32 {
		return errTrust
	}
	ci := catalogInfo{
		catalog: cat, member: path, tag: windows.StringToUTF16Ptr(fmt.Sprintf("%X", hash)),
		file: windows.Handle(f.Fd()), hash: &hash[0], hashLen: n, admin: ctx,
	}
	ci.size = uint32(unsafe.Sizeof(ci))
	err = verifyTrust(windows.WTD_CHOICE_CATALOG, unsafe.Pointer(&ci))
	runtime.KeepAlive(f)
	return err
}

func verifyFiles(ctx windows.Handle, folder string) error {
	for i, c := range media.Files[:2] {
		if err := verifyPair(ctx, filepath.Join(folder, media.Files[i+2].Name), filepath.Join(folder, c.Name)); err != nil {
			return err
		}
	}
	return nil
}

// Add catalogs only via Windows' catalog administrator. Use a fresh name so
// rollback never refers to the name of an existing Windows package.
func (s *system) addCatalog(i int) error {
	src, err := windows.UTF16PtrFromString(filepath.Join(s.staging, media.Files[i+2].Name))
	if err != nil {
		return err
	}
	name := windows.StringToUTF16Ptr(fmt.Sprintf("%s-%d.cat", filepath.Base(s.staging), i))
	ref, _, _ := addCat.Call(uintptr(s.admin), uintptr(unsafe.Pointer(src)), uintptr(unsafe.Pointer(name)), 0)
	if ref == 0 {
		return errTrust
	}
	s.catalogs[i] = name
	releaseCat.Call(uintptr(s.admin), ref, 0)
	return nil
}
func (s *system) removeCatalog(i int) error {
	if s.catalogs[i] == nil {
		return errTrust
	}
	ok, _, _ := removeCat.Call(uintptr(s.admin), uintptr(unsafe.Pointer(s.catalogs[i])), 0)
	if ok == 0 {
		return errTrust
	}
	return nil
}
