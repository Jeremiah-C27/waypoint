// Waypoint's Windows Server media reader. Read the approved WIM resources
// directly from Microsoft's English x64 Server 2022 ISO or the same local
// ISO/install.wim. No other files from the image are installed or executed.
package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	_ "embed"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"time"

	"github.com/Microsoft/go-winio/wim/lzx"
)

//go:embed server2022.json
var manifest []byte

type component struct {
	Name, Path           string
	Offset               int64
	Size, PackedSize     int
	SHA256, PackedSHA256 string
}

var media struct {
	Source                      string
	WimSize, IsoSize, WimOffset int64
	Files                       []component
}

func init() {
	if json.Unmarshal(manifest, &media) != nil || len(media.Files) != 4 || media.WimOffset < 1 || media.WimSize < 1 || media.WimOffset+media.WimSize > media.IsoSize {
		panic("invalid embedded media manifest")
	}
	for _, c := range media.Files {
		if filepath.Base(c.Name) != c.Name || c.Offset < 0 || c.Size <= 0 || c.Size > 2<<20 || c.PackedSize < 1 ||
			c.Offset+int64(c.PackedSize) > media.WimSize || len(c.SHA256) != 64 || len(c.PackedSHA256) != 64 {
			panic("invalid component metadata")
		}
	}
}

var errMedia = errors.New("the selected media does not match the verified Microsoft Server 2022 x64 image")
var errCorrupt = errors.New("a Windows Server component failed verification")

func fetchRange(ctx context.Context, client *http.Client, c component) ([]byte, error) {
	first := media.WimOffset + c.Offset
	last := first + int64(c.PackedSize) - 1
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, media.Source, nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("Range", fmt.Sprintf("bytes=%d-%d", first, last))
	req.Header.Set("Accept-Encoding", "identity")
	res, err := client.Do(req)
	if err != nil {
		return nil, err
	}
	defer res.Body.Close()
	expected := fmt.Sprintf("bytes %d-%d/%d", first, last, media.IsoSize)
	if res.StatusCode != http.StatusPartialContent || res.Header.Get("Content-Range") != expected {
		return nil, errors.New("Microsoft did not return the requested Server 2022 image range")
	}
	data, err := io.ReadAll(io.LimitReader(res.Body, int64(c.PackedSize)+1))
	if err != nil || len(data) != c.PackedSize {
		return nil, errCorrupt
	}
	return data, nil
}

// A WIM LZX resource has a little-endian offset table followed by 32 KiB
// chunks. Equal-sized chunks are stored verbatim. Authenticate the entire
// compressed resource before calling this decoder, even for a local ISO.
func unpack(data []byte, size int) ([]byte, error) {
	const chunk = 32768
	if size < 1 || size > 2<<20 {
		return nil, errCorrupt
	}
	if len(data) == size {
		return data, nil
	}
	count := (size + chunk - 1) / chunk
	base := 4 * (count - 1)
	if len(data) <= base {
		return nil, errCorrupt
	}
	output := make([]byte, 0, size)
	start := base
	for i := 0; i < count; i++ {
		end := len(data)
		if i < count-1 {
			end = base + int(binary.LittleEndian.Uint32(data[i*4:]))
		}
		limit := min(size-len(output), chunk)
		if end <= start || end > len(data) || end-start > limit {
			return nil, errCorrupt
		}
		if end-start == limit {
			output = append(output, data[start:end]...)
		} else {
			reader, err := lzx.NewReader(bytes.NewReader(data[start:end]), limit)
			if err != nil {
				return nil, errCorrupt
			}
			block, readErr := io.ReadAll(io.LimitReader(reader, int64(limit)+1))
			closeErr := reader.Close()
			if readErr != nil || closeErr != nil || len(block) != limit {
				return nil, errCorrupt
			}
			output = append(output, block...)
		}
		start = end
	}
	return output, nil
}

func (c component) valid(data []byte) bool {
	return len(data) == c.Size && fmt.Sprintf("%x", sha256.Sum256(data)) == c.SHA256
}
func (c component) decode(block []byte) ([]byte, error) {
	if len(block) != c.PackedSize || fmt.Sprintf("%x", sha256.Sum256(block)) != c.PackedSHA256 {
		return nil, errMedia
	}
	data, err := unpack(block, c.Size)
	if err != nil || !c.valid(data) {
		return nil, errCorrupt
	}
	return data, nil
}

func (c component) save(dir string, data []byte) error {
	if !c.valid(data) {
		return errCorrupt
	}
	file, err := os.OpenFile(filepath.Join(dir, c.Name), os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		return err
	}
	_, writeErr := file.Write(data)
	return errors.Join(writeErr, file.Close())
}

func prepare(ctx context.Context, source, dest string) error {
	var f *os.File
	var start int64
	if source != "" {
		var err error
		f, err = os.Open(source)
		if err != nil {
			return err
		}
		defer f.Close()
		info, err := f.Stat()
		if err != nil || !info.Mode().IsRegular() {
			return errMedia
		}
		switch info.Size() {
		case media.IsoSize:
			start = media.WimOffset
		case media.WimSize:
			start = 0
		default:
			return errMedia
		}
	}
	client := &http.Client{Timeout: 30 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	defer client.CloseIdleConnections()
	for _, c := range media.Files {
		var block []byte
		var err error
		if f != nil {
			block = make([]byte, c.PackedSize)
			_, err = f.ReadAt(block, start+c.Offset)
		} else {
			block, err = fetchRange(ctx, client, c)
		}
		if err != nil {
			return err
		}
		data, err := c.decode(block)
		if err != nil {
			return err
		}
		if err = c.save(dest, data); err != nil {
			return err
		}
	}
	return nil
}

func readPinned(dir string, c component) ([]byte, error) {
	root, err := os.OpenRoot(dir)
	if err != nil {
		return nil, err
	}
	defer root.Close()
	st, err := root.Lstat(c.Name)
	if err != nil || !st.Mode().IsRegular() || st.Size() != int64(c.Size) {
		return nil, errCorrupt
	}
	f, err := root.Open(c.Name)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	data, err := io.ReadAll(io.LimitReader(f, int64(c.Size)+1))
	if err != nil || !c.valid(data) {
		return nil, errCorrupt
	}
	return data, nil
}
