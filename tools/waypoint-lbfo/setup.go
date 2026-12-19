package main

import (
	"errors"
	"strconv"
	"strings"
)

var errRetained = errors.New("incomplete cleanup of a new file")

// Some netcfg versions return a generic exit status and print the actual
// HRESULT instead. Accept only a single, unambiguous numeric failure.
func netcfgResult(exit int, output []byte) int {
	if exit != 1 && exit != 0xffffffff && exit != -1 {
		return exit
	}
	var found int
	message := strings.ToLower(strings.ReplaceAll(string(output), "\x00", ""))
	for _, field := range strings.FieldsFunc(message, func(r rune) bool {
		return !(r >= '0' && r <= '9' || r >= 'a' && r <= 'z')
	}) {
		if len(field) != 10 || !strings.HasPrefix(field, "0x") {
			continue
		}
		code, err := strconv.ParseUint(field[2:], 16, 32)
		if err != nil || (code>>24 != 0x80 && code>>16 != 0xe000) {
			continue
		}
		if found != 0 && found != int(code) {
			return exit
		}
		found = int(code)
	}
	if found != 0 {
		return found
	}
	return exit
}

// Only a confirmed rollback carries this tag through UAC to the desktop.
// Keep Win32 codes, common HRESULT facilities and SetupAPI status values
// distinct from process crashes and the helper's own exit codes.
func rejectionCode(code int) int {
	value := uint32(code)
	switch {
	case value <= 0xffff:
		return int(0x5a000000 | value)
	case value>>16 == 0x8004 || value>>16 == 0x8007 || value>>16 == 0x8009 ||
		value>>16 == 0x800b || value>>16 == 0x800f:
		return int(0x5a000000 | (value & 0xffffff))
	case value>>16 == 0xe000:
		return int(0x5ae00000 | (value & 0xffff))
	case value == 0xffffffff:
		return 0x5affffff
	}
	return rejected
}

func parseComponents(output string) (bool, error) {
	var baseline, present bool
	for _, word := range strings.Fields(strings.ToLower(strings.ReplaceAll(output, "\x00", ""))) {
		switch word {
		case "ms_tcpip", "ms_tcpip6":
			baseline = true
		case "ms_lbfo":
			present = true
		}
	}
	if !baseline {
		return false, errors.New("could not read the Windows network component list")
	}
	return present, nil
}

// Exit codes shared with src/system/lbfo.rs. The launcher treats any other
// exit code (including process termination) as an unconfirmed outcome.
const (
	success       = 0
	restart       = 10
	unconfirmed   = 11
	rejected      = 12
	incomplete    = 13
	busyOrPresent = 14
	trustFailed   = 15
	adminRequired = 16
	mediaMismatch = 17
	fetchFailed   = 18
	ioFailed      = 19
	badRequest    = 20
	stagingFailed = 21
)

type host interface {
	verify() error
	checkEmpty() error
	addCatalog(int) error
	copyDriver() error
	addService() error
	installComponent() (int, error)
	verifyComponent() (bool, error)
	rollback(string) error
}

func install(h host) int {
	if h.verify() != nil {
		return trustFailed
	}
	if h.checkEmpty() != nil {
		return busyOrPresent
	}

	var owned []string
	undo := func(status int) int {
		for i := len(owned) - 1; i >= 0; i-- {
			if h.rollback(owned[i]) != nil {
				return incomplete
			}
		}
		return status
	}
	for _, step := range []struct {
		name  string
		apply func() error
	}{
		{"inf-cat", func() error { return h.addCatalog(0) }},
		{"sys-cat", func() error { return h.addCatalog(1) }},
		{"driver", h.copyDriver},
		{"service", h.addService},
	} {
		if err := step.apply(); err != nil {
			if errors.Is(err, errRetained) {
				return incomplete
			}
			return undo(stagingFailed)
		}
		owned = append(owned, step.name)
	}

	// A lost response, restart, or inconclusive reread may leave a working
	// component. Never tear down a possibly bound driver or retry the change.
	code, err := h.installComponent()
	if err != nil {
		return unconfirmed
	}
	if code == 3010 || code == 0x0004a020 {
		return restart
	}
	if uint32(code)>>28 == 0xc {
		return unconfirmed
	}
	found, err := h.verifyComponent()
	if err != nil {
		return unconfirmed
	}
	if code == 0 && found {
		return success
	}
	if code != 0 && !found {
		return undo(rejectionCode(code))
	}
	return unconfirmed
}
