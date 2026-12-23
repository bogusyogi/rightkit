// Package eventlog reads a running app's append-only event log from a byte offset and waits for
// lines in it. The path and the line words come from the caller.
package eventlog

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// Since is the text after offset; the whole file when it is now shorter (rotated), empty when
// missing.
func Since(path string, offset uint64) (log string, err error) {
	file, err := os.Open(path)
	if errors.Is(err, fs.ErrNotExist) {
		return "", nil
	}
	if err != nil {
		return "", fmt.Errorf("open %s: %w", path, err)
	}
	defer func() { err = errors.Join(err, file.Close()) }()
	meta, err := file.Stat()
	if err != nil {
		return "", fmt.Errorf("stat %s: %w", path, err)
	}
	from := offset
	if uint64(meta.Size()) < offset {
		from = 0
	}
	if _, err := file.Seek(int64(from), io.SeekStart); err != nil {
		return "", fmt.Errorf("seek %s: %w", path, err)
	}
	body, err := io.ReadAll(file)
	if err != nil {
		return "", fmt.Errorf("read %s: %w", path, err)
	}
	return strings.ToValidUTF8(string(body), "\uFFFD"), nil
}

// ReadSince is Since, failing the test on a read error.
func ReadSince(t owner.TB, path string, offset uint64) string {
	t.Helper()
	log, err := Since(path, offset)
	if err != nil {
		t.Fatalf("%s: %v", path, err)
	}
	return log
}

// Len is the current length, 0 when missing; any other error fails the test.
func Len(t owner.TB, path string) uint64 {
	t.Helper()
	meta, err := os.Stat(path)
	if errors.Is(err, fs.ErrNotExist) {
		return 0
	}
	if err != nil {
		t.Fatalf("stat %s: %v", path, err)
	}
	return uint64(meta.Size())
}

// Events is the lines of log that are JSON objects, in order.
func Events(log string) []map[string]any {
	var out []map[string]any
	for _, line := range strings.Split(log, "\n") {
		var value map[string]any
		if json.Unmarshal([]byte(line), &value) == nil && value != nil {
			out = append(out, value)
		}
	}
	return out
}

// LinesWith is the lines of log that contain needle, joined for a failure message.
func LinesWith(log, needle string) string {
	var out []string
	for _, line := range strings.Split(strings.TrimSuffix(log, "\n"), "\n") {
		line = strings.TrimSuffix(line, "\r")
		if log != "" && strings.Contains(line, needle) {
			out = append(out, line)
		}
	}
	return strings.Join(out, " | ")
}

// WaitForAny waits until the text after offset holds any of needles and returns it; it fails the
// test with what.
func WaitForAny(t owner.TB, path, what string, timeout time.Duration, offset uint64, needles []string) string {
	t.Helper()
	return liveapp.WaitUntil(t, what, timeout, func() (string, bool, error) {
		log, err := Since(path, offset)
		if err != nil {
			return "", false, err
		}
		for _, needle := range needles {
			if strings.Contains(log, needle) {
				return log, true, nil
			}
		}
		return "", false, nil
	})
}
