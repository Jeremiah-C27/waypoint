package main

import (
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
	"unsafe"

	"golang.org/x/sys/windows"
)

// Ask Windows for a separate UAC approval. Only the supervisor PID and two
// anonymous pipe handle numbers appear on the command line.
type shellExecuteInfo struct {
	size, mask                   uint32
	hwnd                         windows.HWND
	verb, file, args, dir        *uint16
	show                         int32
	instance, idList, class, key uintptr
	hotKey                       uint32
	icon                         uintptr
	process                      windows.Handle
}

func startElevated(input, output *os.File) (func(), error) {
	self, err := os.Executable()
	if err != nil {
		return nil, errApproval
	}
	dir, err := windows.GetSystemDirectory()
	if err != nil {
		return nil, errApproval
	}
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	if err = windows.CoInitializeEx(0, windows.COINIT_APARTMENTTHREADED|windows.COINIT_DISABLE_OLE1DDE); err != nil {
		return nil, errApproval
	}
	defer windows.CoUninitialize()
	command := fmt.Sprintf("adapter %d %d %d", os.Getpid(), input.Fd(), output.Fd())
	info := shellExecuteInfo{mask: 0x40 | 0x100, verb: windows.StringToUTF16Ptr("runas"),
		file: windows.StringToUTF16Ptr(self), args: windows.StringToUTF16Ptr(command), dir: windows.StringToUTF16Ptr(dir)}
	info.size = uint32(unsafe.Sizeof(info))
	run := windows.NewLazySystemDLL("shell32.dll").NewProc("ShellExecuteExW")
	ok, _, _ := run.Call(uintptr(unsafe.Pointer(&info)))
	if ok == 0 || info.process == 0 {
		return nil, errApproval
	}
	return func() {
		windows.WaitForSingleObject(info.process, windows.INFINITE)
		windows.CloseHandle(info.process)
	}, nil
}

func copyPipe(from windows.Handle, arg string, access uint32) (*os.File, error) {
	n, err := strconv.ParseUint(arg, 10, 64)
	if err != nil || n == 0 {
		return nil, errApproval
	}
	var pipe windows.Handle
	if windows.DuplicateHandle(from, windows.Handle(n), windows.CurrentProcess(), &pipe, access, false, 0) != nil {
		return nil, errApproval
	}
	kind, err := windows.GetFileType(pipe)
	if err != nil || kind != windows.FILE_TYPE_PIPE {
		windows.CloseHandle(pipe)
		return nil, errApproval
	}
	return os.NewFile(uintptr(pipe), "waypoint-teleport"), nil
}

func elevated(args []string) int {
	if len(args) != 3 || !windows.GetCurrentProcessToken().IsElevated() {
		return 2
	}
	pid, err := strconv.ParseUint(args[0], 10, 32)
	if err != nil || pid == 0 {
		return 2
	}
	parent, err := windows.OpenProcess(windows.PROCESS_QUERY_LIMITED_INFORMATION|windows.PROCESS_DUP_HANDLE, false, uint32(pid))
	if err != nil {
		return 2
	}
	defer windows.CloseHandle(parent)
	var path [32768]uint16
	n := uint32(len(path))
	self, err := os.Executable()
	if err != nil || windows.QueryFullProcessImageName(parent, 0, &path[0], &n) != nil || !strings.EqualFold(self, windows.UTF16ToString(path[:n])) {
		return 2
	}
	in, err := copyPipe(parent, args[1], windows.GENERIC_READ)
	if err != nil {
		return 2
	}
	defer in.Close()
	out, err := copyPipe(parent, args[2], windows.GENERIC_WRITE)
	if err != nil {
		return 2
	}
	defer out.Close()
	return runAdapter(in, out)
}

// Request HighQoS only for the time-sensitive adapter setup. The helper
// returns to Windows-managed scheduling for the established tunnel.
func setupScheduling() func() {
	const processPowerThrottling = 4
	const executionSpeed = 1
	set := windows.NewLazySystemDLL("kernel32.dll").NewProc("SetProcessInformation")
	if set.Find() != nil {
		return func() {}
	}
	policy := func(mask uint32) bool {
		state := [3]uint32{1, mask, 0}
		ok, _, _ := set.Call(uintptr(windows.CurrentProcess()), processPowerThrottling, uintptr(unsafe.Pointer(&state)), unsafe.Sizeof(state))
		return ok != 0
	}
	if !policy(executionSpeed) {
		return func() {}
	}
	return func() { policy(0) }
}
