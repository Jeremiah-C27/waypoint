package main

import (
	"bytes"
	"crypto/aes"
	"crypto/cipher"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"sync"

	"tailscale.com/atomicfile"
	"tailscale.com/ipn"
)

const stateHeader = "Waypoint-state-v1\x00"

var invalidState = errors.New("cannot open account state")

type sealedStore struct {
	mu   sync.Mutex
	path string
	aead cipher.AEAD
	aad  []byte
	rows map[ipn.StateKey][]byte
}

func openState(dir string, key []byte) (*sealedStore, error) {
	if len(key) != 32 {
		return nil, invalidState
	}
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, err
	}
	aead, err := cipher.NewGCMWithRandomNonce(block)
	if err != nil {
		return nil, err
	}
	s := &sealedStore{path: filepath.Join(dir, "tailscaled.state"), aead: aead, aad: []byte(stateHeader + filepath.Base(dir)), rows: make(map[ipn.StateKey][]byte)}
	info, err := os.Lstat(s.path)
	if errors.Is(err, os.ErrNotExist) {
		return s, s.persist()
	}
	if err != nil || !info.Mode().IsRegular() || info.Size() > 16<<20 {
		return nil, invalidState
	}
	raw, err := os.ReadFile(s.path)
	if err != nil {
		return nil, err
	}
	defer clear(raw)
	sealed := bytes.HasPrefix(raw, []byte(stateHeader))
	if sealed {
		raw, err = aead.Open(nil, nil, raw[len(stateHeader):], s.aad)
		if err != nil {
			return nil, invalidState
		}
		defer clear(raw)
	}
	if json.Unmarshal(raw, &s.rows) != nil || s.rows == nil {
		return nil, invalidState
	}
	if !sealed {
		if err = s.persist(); err != nil {
			return nil, err
		}
	}
	return s, nil
}

func (s *sealedStore) persist() error {
	raw, err := json.Marshal(s.rows)
	if err != nil {
		return err
	}
	defer clear(raw)
	encrypted := s.aead.Seal([]byte(stateHeader), nil, raw, s.aad)
	if len(encrypted) > 16<<20 {
		return invalidState
	}
	return atomicfile.WriteFile(s.path, encrypted, 0600)
}

func (s *sealedStore) ReadState(k ipn.StateKey) ([]byte, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	v, ok := s.rows[k]
	if !ok {
		return nil, ipn.ErrStateNotExist
	}
	return bytes.Clone(v), nil
}
func (s *sealedStore) WriteState(k ipn.StateKey, b []byte) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	old, ok := s.rows[k]
	if (ok == (b != nil)) && bytes.Equal(old, b) {
		return nil
	}
	if b == nil {
		delete(s.rows, k)
	} else {
		s.rows[k] = bytes.Clone(b)
	}
	if err := s.persist(); err != nil {
		clear(s.rows[k])
		if ok {
			s.rows[k] = old
		} else {
			delete(s.rows, k)
		}
		return err
	}
	clear(old)
	return nil
}
