package main

import (
	"context"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/svc"
	"golang.org/x/sys/windows/svc/mgr"
)

const serviceName = "MsLbfoProvider"

var errState = errors.New("Windows LBFO state could not be confirmed")

type system struct {
	systemDir, staging string
	admin              windows.Handle
	catalogs           [2]*uint16
	manager            *mgr.Mgr
	service            *mgr.Service
	driver             os.FileInfo
}

func (s *system) driverPath() string {
	return filepath.Join(s.systemDir, "drivers", media.Files[1].Name)
}
func (s *system) verify() error { return verifyFiles(s.admin, s.staging) }

func (s *system) netcfg(ctx context.Context, args ...string) *exec.Cmd {
	cmd := exec.CommandContext(ctx, filepath.Join(s.systemDir, "netcfg.exe"), args...)
	cmd.Dir = s.systemDir
	cmd.SysProcAttr = &syscall.SysProcAttr{CreationFlags: windows.CREATE_NO_WINDOW}
	return cmd
}

func (s *system) componentPresent() (bool, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	// /s n lists all network components. Require a known baseline so a
	// localized error or empty response can never mean "absent".
	output, err := s.netcfg(ctx, "/s", "n").Output()
	if err != nil {
		return false, err
	}
	return parseComponents(string(output))
}

func (s *system) checkEmpty() error {
	wd, err := windows.GetSystemWindowsDirectory()
	if err != nil {
		return err
	}
	for _, target := range []string{s.driverPath(), filepath.Join(wd, "INF", media.Files[0].Name)} {
		if _, err = os.Lstat(target); !os.IsNotExist(err) {
			return errState
		}
	}
	service, err := s.manager.OpenService(serviceName)
	if err == nil {
		service.Close()
		return errState
	}
	if !errors.Is(err, windows.ERROR_SERVICE_DOES_NOT_EXIST) {
		return errState
	}
	if present, err := s.componentPresent(); err != nil || present {
		return errState
	}
	return nil
}

func (s *system) copyDriver() error {
	c := media.Files[1]
	data, err := readPinned(s.staging, c)
	if err != nil {
		return err
	}
	f, err := os.OpenFile(s.driverPath(), os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		return err
	}
	s.driver, err = f.Stat()
	if err == nil {
		_, err = f.Write(data)
	}
	err = errors.Join(err, f.Close())
	if err != nil {
		if s.removeDriver(false) != nil {
			return errRetained
		}
		return err
	}
	return nil
}

func (s *system) addService() error {
	var err error
	// The in-box INF describes the network filter only. Match the companion
	// Server service definition, without editing any registry keys.
	s.service, err = s.manager.CreateService(serviceName, `System32\drivers\MsLbfoProvider.sys`, mgr.Config{
		DisplayName: "Microsoft Load Balancing/Failover Provider",
		ServiceType: windows.SERVICE_KERNEL_DRIVER, StartType: mgr.StartManual,
		ErrorControl: mgr.ErrorNormal, LoadOrderGroup: "NDIS",
	})
	return err
}

func (s *system) installComponent() (int, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	cmd := s.netcfg(ctx, "/l", filepath.Join(s.staging, media.Files[0].Name), "/c", "s", "/i", "ms_lbfo")
	output, err := cmd.CombinedOutput()
	if ctx.Err() != nil {
		return -1, ctx.Err()
	}
	if err != nil {
		var status *exec.ExitError
		if !errors.As(err, &status) {
			return -1, err
		}
		return netcfgResult(status.ExitCode(), output), nil
	}
	return 0, nil
}

func (s *system) verifyComponent() (bool, error) {
	present, err := s.componentPresent()
	if err != nil || !present {
		return present, err
	}
	if _, err = readPinned(filepath.Dir(s.driverPath()), media.Files[1]); err != nil {
		return false, err
	}
	cfg, err := s.service.Config()
	if err != nil || cfg.ServiceType != windows.SERVICE_KERNEL_DRIVER ||
		!strings.EqualFold(filepath.Base(cfg.BinaryPathName), media.Files[1].Name) {
		return false, errState
	}
	return true, nil
}

func (s *system) removeDriver(checkHash bool) error {
	current, err := os.Lstat(s.driverPath())
	if err != nil || s.driver == nil || !os.SameFile(s.driver, current) {
		return errState
	}
	if checkHash {
		if _, err = readPinned(filepath.Dir(s.driverPath()), media.Files[1]); err != nil {
			return err
		}
	}
	return os.Remove(s.driverPath())
}
func (s *system) rollback(step string) error {
	switch step {
	case "service":
		status, err := s.service.Query()
		if err != nil || status.State != svc.Stopped {
			return errState
		}
		if err = s.service.Delete(); err != nil {
			return err
		}
		err = s.service.Close()
		s.service = nil
		return err
	case "driver":
		return s.removeDriver(true)
	case "sys-cat":
		return s.removeCatalog(1)
	case "inf-cat":
		return s.removeCatalog(0)
	}
	return errState
}

// Keep privilege and input separate. Copy only the four expected files into
// a new system-owned folder, recheck every byte, then work there exclusively.
func installFrom(folder string, admin windows.Handle) int {
	sys, err := windows.GetSystemDirectory()
	if err != nil {
		return ioFailed
	}
	staging, err := os.MkdirTemp(sys, "WaypointLBFO-")
	if err != nil {
		return ioFailed
	}
	defer os.RemoveAll(staging)
	for _, c := range media.Files {
		data, err := readPinned(folder, c)
		if err != nil {
			return mediaMismatch
		}
		if c.save(staging, data) != nil {
			return ioFailed
		}
	}
	manager, err := mgr.Connect()
	if err != nil {
		return adminRequired
	}
	defer manager.Disconnect()
	s := &system{systemDir: sys, staging: staging, admin: admin, manager: manager}
	defer func() {
		if s.service != nil {
			s.service.Close()
		}
	}()
	return install(s)
}
