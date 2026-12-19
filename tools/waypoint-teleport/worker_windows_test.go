package main

import (
	"fmt"
	"io"
	"os"
	"testing"

	"golang.org/x/sys/windows"
)

func TestWindowsAdapterPipes(t *testing.T) {
	from, err := windows.OpenProcess(windows.PROCESS_QUERY_LIMITED_INFORMATION|windows.PROCESS_DUP_HANDLE, false, uint32(os.Getpid()))
	if err != nil {
		t.Fatal(err)
	}
	defer windows.CloseHandle(from)
	reader, writer, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	defer reader.Close()
	defer writer.Close()
	duplicate := func(f *os.File, rights uint32) *os.File {
		pipe, err := copyPipe(from, fmt.Sprint(f.Fd()), rights)
		if err != nil {
			t.Fatal("duplicate process pipe", err)
		}
		t.Cleanup(func() { pipe.Close() })
		return pipe
	}
	r := duplicate(reader, windows.GENERIC_READ)
	w := duplicate(writer, windows.GENERIC_WRITE)
	reader.Close()
	writer.Close()
	if _, err := w.Write([]byte("test message")); err != nil {
		t.Fatal(err)
	}
	w.Close()
	if got, err := io.ReadAll(r); err != nil || string(got) != "test message" {
		t.Fatal("missing data or EOF", err)
	}
	disk, err := os.CreateTemp(t.TempDir(), "file")
	if err != nil {
		t.Fatal(err)
	}
	defer disk.Close()
	if f, err := copyPipe(from, fmt.Sprint(disk.Fd()), windows.GENERIC_READ); err != errApproval || f != nil {
		t.Fatal("accepted a disk file")
	}
}

func TestPackagedWindowsDriverDigest(t *testing.T) {
	if os.Getenv("WAYPOINT_WINDOWS_TEST") != "isolated" {
		t.Skip("requires the packaged DLL in the isolated test folder")
	}
	f, err := holdDriver()
	if err != nil {
		t.Fatal(err)
	}
	f.Close()
}
