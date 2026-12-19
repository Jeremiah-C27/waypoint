package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

type transport func(*http.Request) (*http.Response, error)

func (t transport) RoundTrip(r *http.Request) (*http.Response, error) { return t(r) }

func TestHTTPRequiresExactMicrosoftByteRange(t *testing.T) {
	for _, failure := range []string{"wrong start", "whole ISO", "short reply", "extra byte", "ok"} {
		t.Run(failure, func(t *testing.T) {
			netClient := &http.Client{Transport: transport(func(req *http.Request) (*http.Response, error) {
				want := fmt.Sprintf("bytes=%d-%d", media.WimOffset+99, media.WimOffset+101)
				if req.Header.Get("Range") != want || req.URL.Scheme != "https" || req.URL.Host != "software-static.download.prss.microsoft.com" {
					t.Fatal("unexpected request")
				}
				body := "abc"
				status := 206
				span := fmt.Sprintf("bytes %d-%d/%d", media.WimOffset+99, media.WimOffset+101, media.IsoSize)
				switch failure {
				case "wrong start":
					span = "bytes 0-2/3"
				case "whole ISO":
					status = 200
				case "short reply":
					body = "ab"
				case "extra byte":
					body = "abcd"
				}
				return &http.Response{StatusCode: status, Header: http.Header{"Content-Range": []string{span}}, Body: io.NopCloser(strings.NewReader(body))}, nil
			})}
			data, err := fetchRange(context.Background(), netClient, component{Offset: 99, PackedSize: 3})
			if failure == "ok" && (err != nil || string(data) != "abc") {
				t.Fatal(err)
			}
			if failure != "ok" && err == nil {
				t.Fatal("accepted bad range")
			}
		})
	}
}

func TestPinsBeforeAndAfterUnpackingAndNoOverwrite(t *testing.T) {
	content := []byte("abc")
	c := component{Name: "example.inf", PackedSize: 3, Size: 3, SHA256: fmt.Sprintf("%x", sha256.Sum256(content))}
	c.PackedSHA256 = c.SHA256
	for _, bad := range [][]byte{nil, []byte("abd"), []byte("abcdef")} {
		if _, err := c.decode(bad); err == nil {
			t.Fatal("accepted changed WIM range")
		}
	}
	dest := t.TempDir()
	if err := c.save(dest, content); err != nil {
		t.Fatal(err)
	}
	if err := c.save(dest, content); err == nil {
		t.Fatal("overwrote an existing file")
	}
	c.SHA256 = "other"
	if _, err := c.decode(content); err == nil {
		t.Fatal("accepted unverified payload")
	}
	if _, err := unpack(bytes.Repeat([]byte{255}, 16), 33000); err == nil {
		t.Fatal("accepted a bad chunk table")
	}
}

func TestOriginalServerImage(t *testing.T) {
	if os.Getenv("WAYPOINT_CHECK_MICROSOFT_MEDIA") != "1" {
		t.Skip("optional direct Microsoft media verification")
	}
	dest := t.TempDir()
	if err := prepare(context.Background(), os.Getenv("WAYPOINT_WIM"), dest); err != nil {
		t.Fatal(err)
	}
	for _, part := range media.Files {
		data, err := os.ReadFile(filepath.Join(dest, part.Name))
		if err != nil || !part.valid(data) {
			t.Fatal(part.Name, err)
		}
		if root := os.Getenv("WAYPOINT_WIM_PROOF"); root != "" {
			other, err := os.ReadFile(filepath.Join(root, part.Name))
			if err != nil || !bytes.Equal(other, data) {
				t.Fatal("independent extraction mismatch", part.Name, err)
			}
		}
	}
}
