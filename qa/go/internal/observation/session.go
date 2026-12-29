// Package observation carries a tester's typed session facts to qa-journeys.
// The app never selects tests or supplies a verdict.
package observation

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"os"
	"slices"
	"strings"

	"github.com/bogusyogi/rightkit/qa/go/internal/jsondoc"
)

const (
	FileEnv  = "RIGHTKIT_JOURNEY_SESSION_FILE"
	ResetEnv = "RIGHTKIT_JOURNEY_RESET"
	Schema   = "rightkit.journey-session/2"
)

// What the close of a session, the restore of the owner's data and the reopening of the normal product came to. Each is
// its own fact: one never stands for another, and none changes what a test reported.
const (
	Closed       = "closed"       // the app and every process it started are gone
	Verified     = "verified"     // the owner's data was put back and compared
	Unchanged    = "unchanged"    // an isolated session: the owner's data was compared and never changed
	Opened       = "opened"       // the normal product opened again and read its data
	NotChecked   = "not-checked"  // the app gives no Reopen
	NotRequired  = "not-required" // an isolated session never took the product's data
	Unsuccessful = "failed"
)

type Session struct {
	Schema    string `json:"schema"`
	App       string `json:"app"`
	WorkerPID int    `json:"worker_pid"`
	AppPID    int    `json:"app_pid"`
	AppSHA256 string `json:"app_sha256"`
	// AppCodeSHA256 is CodeDigest of a Mac app; empty for any other program.
	AppCodeSHA256 string   `json:"app_code_sha256,omitempty"`
	HelperSHA256  string   `json:"helper_sha256"`
	Reset         string   `json:"reset"`
	Baselines     []string `json:"baselines"`
	// Profile tells isolated profiles apart without naming a folder; "snapshot" is the owner's own, copied first.
	Profile string `json:"profile"`
	// Restarts are the process ids the app had after its first.
	Restarts []int  `json:"restarts,omitempty"`
	Close    string `json:"close"`
	Restore  string `json:"restore"`
	Reopen   string `json:"reopen"`
	Phases   Phases `json:"phases"`
}

// Phases is how long right-ctl took, in milliseconds. The time of the tests is in their own outcomes.
type Phases struct {
	OpenMS    int64 `json:"open_ms"`
	RestartMS int64 `json:"restart_ms"`
	CloseMS   int64 `json:"close_ms"` // the restore included
	ReopenMS  int64 `json:"reopen_ms"`
}

// Unqualified says why a session does not support a pass, or nothing.
func (s *Session) Unqualified() string {
	switch {
	case s.Restore == Unsuccessful:
		return "the restore of the owner's data is not verified"
	case s.Close == Unsuccessful:
		return "the app or a process it started did not end"
	case s.Reopen == Unsuccessful:
		return "the normal product did not reopen its data"
	}
	return ""
}

func Digest(path string) (string, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", err
	}
	h := sha256.New()
	_, err = io.Copy(h, f)
	return hex.EncodeToString(h.Sum(nil)), errors.Join(err, f.Close())
}

func (s *Session) Write(file string) error {
	f, err := os.OpenFile(file, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	err = json.NewEncoder(f).Encode(s)
	return errors.Join(err, f.Sync(), f.Close())
}

// Read reads the record of the session that ran tests. passed are those that reported a pass: each needs its baseline. A test
// that failed or skipped may have none.
func Read(file, app, reset string, pid int, tests, passed []string) (*Session, error) {
	bad := errors.New("no matching session or baseline observation")
	f, err := os.Open(file)
	if err != nil {
		return nil, bad
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() > 1<<20 {
		return nil, bad
	}
	data, err := io.ReadAll(io.LimitReader(f, 1<<20))
	var s Session
	dec := json.NewDecoder(bytes.NewReader(data))
	dec.DisallowUnknownFields()
	if err != nil || jsondoc.Check(data) != nil || dec.Decode(&s) != nil || s.Schema != Schema || s.WorkerPID != pid || pid <= 0 ||
		s.App != app || s.AppPID <= 0 || s.Reset != reset || len(tests) == 0 ||
		s.Profile == "" || !slices.Contains([]string{Closed, Unsuccessful}, s.Close) || !slices.Contains([]string{Verified, Unchanged, Unsuccessful}, s.Restore) ||
		!slices.Contains([]string{Opened, NotChecked, NotRequired, Unsuccessful}, s.Reopen) {
		return nil, bad
	}
	for _, sum := range []string{s.AppSHA256, s.HelperSHA256} {
		if b, err := hex.DecodeString(sum); err != nil || len(b) != sha256.Size || strings.ToLower(sum) != sum {
			return nil, bad
		}
	}
	if b, err := hex.DecodeString(s.AppCodeSHA256); s.AppCodeSHA256 != "" && (err != nil || len(b) != sha256.Size || strings.ToLower(s.AppCodeSHA256) != s.AppCodeSHA256) {
		return nil, bad
	}
	seen := map[string]bool{}
	for _, name := range s.Baselines {
		if seen[name] || !slices.Contains(tests, name) {
			return nil, bad
		}
		seen[name] = true
	}
	for _, name := range passed {
		if !seen[name] {
			return nil, bad
		}
	}
	return &s, nil
}
