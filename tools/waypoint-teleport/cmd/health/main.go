// Read-only USB health client. Only the fixed report is executable.
package main

import (
	"bytes"
	_ "embed"
	"fmt"
	"io"
	"net"
	"os"
	"path/filepath"
	"time"

	"golang.org/x/crypto/ssh"
	"golang.org/x/crypto/ssh/knownhosts"
)

//go:embed status.sh
var status string

const endpoint = "172.16.42.1:22"

func main() {
	if len(os.Args) != 2 {
		return
	}
	if err := run(os.Args[1], os.Stdin, os.Stdout); err != nil {
		os.Exit(1)
	}
}

func local(source string) *net.TCPAddr {
	ip := net.ParseIP(source).To4()
	if ip == nil || ip[0] != 172 || ip[1] != 16 || ip[2] != 42 || ip[3] < 2 || ip[3] == 255 {
		return nil
	}
	return &net.TCPAddr{IP: ip}
}

func run(source string, in io.Reader, out io.Writer) error {
	addr := local(source)
	if addr == nil {
		return fmt.Errorf("invalid USB address")
	}
	home, err := os.UserHomeDir()
	if err != nil {
		return err
	}
	check, err := knownhosts.New(filepath.Join(home, ".ssh", "known_hosts"))
	if err != nil {
		fmt.Fprint(out, "untrusted\x00")
		return err
	}
	dialer := net.Dialer{Timeout: 4 * time.Second, LocalAddr: addr}
	c, err := dialer.Dial("tcp4", endpoint)
	if err != nil {
		return err
	}
	defer c.Close()
	return stream(c, check, in, out)
}

func stream(c net.Conn, check ssh.HostKeyCallback, in io.Reader, out io.Writer) error {
	c.SetDeadline(time.Now().Add(12 * time.Second))
	var fingerprint string
	cfg := ssh.ClientConfig{
		User:              "root",
		HostKeyAlgorithms: []string{ssh.KeyAlgoED25519},
		HostKeyCallback: func(host string, remote net.Addr, key ssh.PublicKey) error {
			if err := check(host, remote, key); err != nil {
				fmt.Fprint(out, "untrusted\x00")
				return err
			}
			fingerprint = ssh.FingerprintSHA256(key)
			return nil
		},
		Auth: []ssh.AuthMethod{ssh.PasswordCallback(func() (string, error) {
			if fingerprint == "" {
				return "", fmt.Errorf("no trusted host")
			}
			if _, err := fmt.Fprintf(out, "host %s\x00", fingerprint); err != nil {
				return "", err
			}
			b, err := io.ReadAll(io.LimitReader(in, 1025))
			defer clear(b)
			if err != nil || len(b) == 0 || len(b) > 1024 || bytes.IndexByte(b, 0) >= 0 {
				return "", fmt.Errorf("invalid input")
			}
			return string(b), nil
		})},
	}
	conn, channels, requests, err := ssh.NewClientConn(c, endpoint, &cfg)
	if err != nil {
		return err
	}
	client := ssh.NewClient(conn, channels, requests)
	defer client.Close()
	session, err := client.NewSession()
	if err != nil {
		return err
	}
	defer session.Close()
	session.Stdout = out
	c.SetDeadline(time.Time{})
	return session.Run("while :; do\n" + status + "\nprintf '\\000' || exit 1\nsleep 1\ndone")
}
