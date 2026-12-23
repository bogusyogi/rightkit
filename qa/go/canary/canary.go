// Package canary holds the secret canaries of leak journeys. A canary is made at run time from the clock, the process id
// and a counter, so no literal secret exists in the source and no two runs share one. It is searched for in bytes (UTF-8
// and UTF-16LE), and every way of formatting it answers "<canary>", so a failure message can name a file but never the
// value.
//
// Every search fails closed: an unreadable entry, an empty surface, an unfollowed link, and an incomplete or truncated
// window read are all errors, never a silent pass.
package canary

import (
	"bytes"
	"encoding/binary"
	"fmt"
	"io"
	"io/fs"
	"math/bits"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"time"
	"unicode/utf16"
)

var counter atomic.Uint64

func mix(x uint64) uint64 {
	x += 0x9E3779B97F4A7C15
	x = (x ^ (x >> 30)) * 0xBF58476D1CE4E5B9
	x = (x ^ (x >> 27)) * 0x94D049BB133111EB
	return x ^ (x >> 31)
}

// Canary is one synthetic secret.
type Canary struct {
	text string
	wide []byte
}

// New is a new synthetic secret, <prefix>-<label>-<32 hex digits>. Neither prefix nor label is secret; label names the
// surface the canary is typed into.
func New(prefix, label string) *Canary {
	count := counter.Add(1) - 1
	a := mix(uint64(time.Now().UnixNano()) ^ bits.RotateLeft64(uint64(os.Getpid()), 32))
	b := mix(a ^ count)
	return FromText(fmt.Sprintf("%s-%s-%016x%016x", prefix, label, a, b))
}

// FromText is a canary for text the test already holds, such as a key the app showed.
func FromText(text string) *Canary {
	units := utf16.Encode([]rune(text))
	wide := make([]byte, 2*len(units))
	for i, u := range units {
		binary.LittleEndian.PutUint16(wide[2*i:], u)
	}
	return &Canary{text: text, wide: wide}
}

// Text is the value, for typing it into the app. Never print it.
func (c Canary) Text() string { return c.text }

// String hides the value.
func (c Canary) String() string { return "<canary>" }

// GoString hides the value.
func (c Canary) GoString() string { return "<canary>" }

// Format hides the value under every verb.
func (c Canary) Format(f fmt.State, _ rune) {
	// Format has no way to answer an error; fmt keeps the writer's own.
	if _, err := io.WriteString(f, "<canary>"); err != nil {
		return
	}
}

// FoundIn reports whether the canary appears in data, as UTF-8 or as UTF-16LE.
func (c Canary) FoundIn(data []byte) bool {
	return c.text != "" && (bytes.Contains(data, []byte(c.text)) || bytes.Contains(data, c.wide))
}

// TextIn reports whether the canary appears in text that the window, the accessibility tree or a reply shows.
func (c Canary) TextIn(text string) bool { return strings.Contains(text, c.text) }

// AnyIn reports whether any canary appears in text.
func AnyIn(canaries []*Canary, text string) bool {
	for _, c := range canaries {
		if c.TextIn(text) {
			return true
		}
	}
	return false
}

// Scan is what ScanTree searched.
type Scan struct {
	Files int
	// SkippedLinks counts links that were not followed: part of the tree was not searched.
	SkippedLinks int
	// Hits are the paths of files that contain the canary. Paths are not secret.
	Hits []string
}

// ScanTree searches every file under root, or root itself when it is a file. A missing or unreadable entry is an error.
func ScanTree(root string, c *Canary) (Scan, error) {
	var scan Scan
	err := walk(root, c, &scan)
	return scan, err
}

func walk(path string, c *Canary, scan *Scan) error {
	info, err := os.Lstat(path)
	if err != nil {
		return fmt.Errorf("stat %s: %w", path, err)
	}
	// ModeIrregular is how Go reports a Windows junction.
	if info.Mode()&(fs.ModeSymlink|fs.ModeIrregular) != 0 {
		scan.SkippedLinks++
		return nil
	}
	if info.IsDir() {
		entries, err := os.ReadDir(path)
		if err != nil {
			return fmt.Errorf("list %s: %w", path, err)
		}
		for _, entry := range entries {
			if err := walk(filepath.Join(path, entry.Name()), c, scan); err != nil {
				return err
			}
		}
		return nil
	}
	if info.Mode().IsRegular() {
		data, err := os.ReadFile(path)
		if err != nil {
			return fmt.Errorf("read %s: %w", path, err)
		}
		scan.Files++
		if c.FoundIn(data) {
			scan.Hits = append(scan.Hits, path)
		}
	}
	return nil
}

// ScanSurface searches one surface (a file or a folder) for every canary. A missing or empty surface is an error, so
// nothing passes unsearched.
func ScanSurface(surface, path string, canaries []*Canary) error {
	for _, c := range canaries {
		scan, err := ScanTree(path, c)
		if err != nil {
			return fmt.Errorf("scan the %s: %w", surface, err)
		}
		if scan.Files == 0 {
			return fmt.Errorf("the %s holds no files, so nothing was searched", surface)
		}
		if scan.SkippedLinks > 0 {
			return fmt.Errorf("the %s holds %d symbolic links that were not followed", surface, scan.SkippedLinks)
		}
		if len(scan.Hits) > 0 {
			return fmt.Errorf("a secret is in the %s: %s", surface, strings.Join(scan.Hits, ", "))
		}
	}
	return nil
}
