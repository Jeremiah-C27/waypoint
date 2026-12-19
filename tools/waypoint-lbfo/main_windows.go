package main

import (
	"context"
	"debug/pe"
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

const (
	cancelled   = 22
	unsupported = 23
)

func stagingFolder(dir string) bool {
	if !filepath.IsAbs(dir) || filepath.Clean(dir) != dir || len(filepath.VolumeName(dir)) != 2 ||
		strings.ContainsAny(dir[2:], ":\"") || !strings.HasPrefix(filepath.Base(dir), "waypoint-lbfo-") {
		return false
	}
	drive, err := windows.UTF16PtrFromString(dir[:3])
	if err != nil || windows.GetDriveType(drive) != windows.DRIVE_FIXED {
		return false
	}
	st, err := os.Lstat(dir)
	return err == nil && st.IsDir() && st.Mode()&os.ModeSymlink == 0
}

// SHELLEXECUTEINFOW. Keep the UAC prompt and Windows policy checks intact.
// Use a process handle to report completion without a writable result file.
type executeInfo struct {
	size, mask                   uint32
	hwnd                         windows.HWND
	verb, file, args, cwd        *uint16
	show                         int32
	instance, idList, class, key uintptr
	hotKey                       uint32
	icon                         uintptr
	process                      windows.Handle
}

func elevate(folder string) int {
	self, err := os.Executable()
	if err != nil {
		return adminRequired
	}
	sys, err := windows.GetSystemDirectory()
	if err != nil {
		return adminRequired
	}
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	if err = windows.CoInitializeEx(0, windows.COINIT_APARTMENTTHREADED|windows.COINIT_DISABLE_OLE1DDE); err != nil {
		return adminRequired
	}
	defer windows.CoUninitialize()
	info := executeInfo{
		mask: 0x40 | 0x100, // SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC
		verb: windows.StringToUTF16Ptr("runas"), file: windows.StringToUTF16Ptr(self),
		args: windows.StringToUTF16Ptr("install " + windows.EscapeArg(folder)), cwd: windows.StringToUTF16Ptr(sys),
	}
	info.size = uint32(unsafe.Sizeof(info))
	execute := windows.NewLazySystemDLL("shell32.dll").NewProc("ShellExecuteExW")
	ok, _, failure := execute.Call(uintptr(unsafe.Pointer(&info)))
	if ok == 0 {
		if errors.Is(failure, windows.ERROR_CANCELLED) {
			return cancelled
		}
		return adminRequired
	}
	if info.process == 0 {
		return unconfirmed
	}
	defer windows.CloseHandle(info.process)
	result, err := windows.WaitForSingleObject(info.process, 300000)
	var code uint32
	if err != nil || result != windows.WAIT_OBJECT_0 || windows.GetExitCodeProcess(info.process, &code) != nil {
		return unconfirmed
	}
	return int(code)
}

func run(args []string) int {
	if len(args) < 2 || len(args) > 3 || !stagingFolder(args[1]) {
		return badRequest
	}
	mode, folder := args[0], args[1]
	if mode != "prepare" && ((mode != "apply" && mode != "install") || len(args) != 2) {
		return badRequest
	}
	var process, native uint16
	if windows.IsWow64Process2(windows.CurrentProcess(), &process, &native) != nil || native != pe.IMAGE_FILE_MACHINE_AMD64 {
		return unsupported
	}

	if mode == "apply" && !windows.GetCurrentProcessToken().IsElevated() {
		return elevate(folder)
	}
	admin, err := catalogAdmin()
	if err != nil {
		return trustFailed
	}
	defer release.Call(uintptr(admin), 0)
	if mode == "prepare" {
		entries, err := os.ReadDir(folder)
		if err != nil || len(entries) != 0 {
			return badRequest
		}
		var source string
		if len(args) == 3 {
			source = args[2]
			if !filepath.IsAbs(source) || len(filepath.VolumeName(source)) != 2 {
				return badRequest
			}
		}
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
		defer cancel()
		if err := prepare(ctx, source, folder); err != nil {
			var pathErr *os.PathError
			if errors.As(err, &pathErr) {
				return ioFailed
			}
			if source != "" || errors.Is(err, errMedia) || errors.Is(err, errCorrupt) {
				return mediaMismatch
			}
			return fetchFailed
		}
		if verifyFiles(admin, folder) != nil {
			return trustFailed
		}
		return success
	}
	if !windows.GetCurrentProcessToken().IsElevated() {
		return adminRequired
	}
	lock, err := windows.CreateMutex(nil, false, windows.StringToUTF16Ptr(`Global\WaypointLBFO-Setup`))
	if lock != 0 {
		defer windows.CloseHandle(lock)
	}
	if err != nil || lock == 0 {
		return busyOrPresent
	}
	return installFrom(folder, admin)
}

func main() { os.Exit(run(os.Args[1:])) }
