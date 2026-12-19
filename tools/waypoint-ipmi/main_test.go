package main

import (
	"bytes"
	"context"
	"encoding/json"
	"strings"
	"testing"
)

func valid() request {
	return request{Address: "192.0.2.33", Port: 623, User: "operator", Password: "stand-in-secret", Cipher: 17, Op: "overview"}
}

const testID = "00112233445566778899aabbccddeeff"

func TestRejectUnknownCommandsAndInvalidLogins(t *testing.T) {
	if !valid().valid() {
		t.Fatal("invalid baseline")
	}
	for _, mutate := range []func(*request){
		func(q *request) { q.Op = "raw" },
		func(q *request) { q.Op = "off" },
		func(q *request) { q.Cipher = 0 },
		func(q *request) { q.Address = "224.0.0.1" },
		func(q *request) { q.Address = "example.test" },
		func(q *request) { q.Port = 0 },
		func(q *request) { q.User = strings.Repeat("a", 17) },
		func(q *request) { q.Password = strings.Repeat("b", 21) },
		func(q *request) { q.Password = "" },
		func(q *request) { q.ExpectID = strings.Repeat("0", 32) },
	} {
		q := valid()
		mutate(&q)
		if q.valid() {
			t.Fatal("invalid input accepted")
		}
	}
}

func TestMutationNeedsSamePowerControllerAndExplicitApproval(t *testing.T) {
	for _, tc := range []struct {
		operation string
		power     bool
		id        string
		confirm   bool
		wantCalls int
	}{
		{"off", true, testID, true, 1},
		{"on", false, testID, true, 1},
		{"reset", true, "10112233445566778899aabbccddeeff", true, 0},
		{"off", false, testID, true, 0},
		{"cycle", true, testID, false, 0},
		{"on", true, testID, true, 0},
		{"soft", true, "", true, 0},
		{"identify", false, testID, true, 1},
	} {
		q := valid()
		q.Op = tc.operation
		q.ExpectID = testID
		expected := tc.operation != "on" && tc.operation != "identify"
		q.ExpectOn = &expected
		sends := 0
		r := guard(q, &summary{ID: tc.id, On: tc.power}, func() bool { return tc.confirm }, func() error { sends++; return context.DeadlineExceeded })
		if sends != tc.wantCalls || r.Accepted {
			t.Fatalf("%s: got %d writes, accepted %t", tc.operation, sends, r.Accepted)
		}
		if sends == 1 && r.Error != "uncertain" {
			t.Fatalf("lost response was not flagged for %s", tc.operation)
		}
	}
}

func TestNoSecretOrErrorEcho(t *testing.T) {
	for _, q := range []string{"", `{"op":"raw","password":"fake-test-string"}`, strings.Repeat("X", 5000)} {
		var out bytes.Buffer
		run(strings.NewReader(q), &out)
		var r reply
		if json.Unmarshal(out.Bytes(), &r) != nil || r.Error != "invalid" || strings.Contains(out.String(), "fake-test-string") {
			t.Fatal("invalid or unsafe error output")
		}
	}
}
