// Package eventlog is the Go form of event_log.rs: it reads a running app's append-only event log from a
// byte offset, so a caller that took the length before launch reads only what its own run appended, and
// waits for lines in it. The path and the line words come from the caller. No failure quotes the log.
package eventlog

import (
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

// Len is the current length of the log, 0 when it is missing.
func Len(path string) (int64, error) {
	info, err := os.Stat(path)
	if errors.Is(err, fs.ErrNotExist) {
		return 0, nil
	}
	if err != nil {
		return 0, err
	}
	return info.Size(), nil
}

// Since is the text after offset: the whole file when it is now shorter (rotated), empty when missing.
func Since(path string, offset int64) (text string, err error) {
	file, err := os.Open(path)
	if errors.Is(err, fs.ErrNotExist) {
		return "", nil
	}
	if err != nil {
		return "", err
	}
	defer func() { err = errors.Join(err, file.Close()) }()
	info, err := file.Stat()
	if err != nil {
		return "", err
	}
	if info.Size() < offset {
		offset = 0
	}
	if _, err := file.Seek(offset, io.SeekStart); err != nil {
		return "", err
	}
	bytes, err := io.ReadAll(file)
	if err != nil {
		return "", err
	}
	return strings.ToValidUTF8(string(bytes), "\uFFFD"), nil
}

// Mark is Len inside a test: what is appended from here on starts at it. It fails the test.
func Mark(t owner.TB, path string) int64 {
	t.Helper()
	mark, err := Len(path)
	if err != nil {
		t.Fatalf("the app's event log: %v", err)
	}
	return mark
}

// From is Since inside a test. It fails the test.
func From(t owner.TB, path string, offset int64) string {
	t.Helper()
	text, err := Since(path, offset)
	if err != nil {
		t.Fatalf("the app's event log: %v", err)
	}
	return text
}

// WaitForAny waits until the text after offset holds any of needles and returns it; it fails the test
// with what otherwise.
func WaitForAny(t owner.TB, path, what string, timeout time.Duration, offset int64, needles ...string) string {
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
		return "", false, fmt.Errorf("none of %q is in the log", needles)
	})
}
