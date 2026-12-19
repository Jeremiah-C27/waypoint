package main

import (
	"os"
	"os/exec"
)

func startElevated(input, output *os.File) (func(), error) {
	program, err := os.Executable()
	if err != nil {
		return nil, errApproval
	}
	cmd := exec.Command(program, "adapter")
	if os.Geteuid() != 0 {
		cmd = exec.Command("/usr/bin/pkexec", "--disable-internal-agent", program, "adapter")
	}
	cmd.Stdin = input
	cmd.Stdout = output
	if err := cmd.Start(); err != nil {
		return nil, errApproval
	}
	return func() { _ = cmd.Wait() }, nil
}

func elevated(args []string) int {
	if len(args) != 0 || os.Geteuid() != 0 {
		return 2
	}
	return runAdapter(os.Stdin, os.Stdout)
}
