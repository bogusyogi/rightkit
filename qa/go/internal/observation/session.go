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
	"path/filepath"
	"runtime"
	"slices"
	"strings"

	"github.com/bogusyogi/rightkit/qa/go/internal/jsondoc"
)

const (
	FileEnv  = "RIGHTKIT_JOURNEY_SESSION_FILE"
	ResetEnv = "RIGHTKIT_JOURNEY_RESET"
	// SurfaceEnv is the journey's surface. Only a native one may show the app's window.
	SurfaceEnv = "RIGHTKIT_JOURNEY_SURFACE"
	// AppEnv and HelperEnv name the app and the right-ctl a session may start: the SHA-256 of Gate's file, then, on a Mac,
	// of its code without a signature.
	AppEnv    = "RIGHTKIT_JOURNEY_APP_SHA256"
	HelperEnv = "RIGHTKIT_JOURNEY_RIGHT_CTL_SHA256"
	Schema    = "rightkit.journey-session/3"
)

// What the close of a session, the restore of the owner's data and the reopening of the normal product came to. Each is
// its own fact: one never stands for another, and none changes what a test reported.
const (
	Closed       = "closed"       // the app and every process it started are gone
	Verified     = "verified"     // the owner's data was put back and compared
	Separate     = "separate"     // an isolated session: its data folder is not the owner's, which was never read, so nothing says it is unchanged
	Opened       = "opened"       // the normal product opened again and read its data
	NotChecked   = "not-checked"  // the app gives no Reopen
	NotRequired  = "not-required" // an isolated session never took the product's data
	Unsuccessful = "failed"
)

// Isolated is the one Profile a record may have.
const Isolated = "isolated"

type Session struct {
	Schema    string `json:"schema"`
	App       string `json:"app"`
	WorkerPID int    `json:"worker_pid"`
	AppPID    int    `json:"app_pid"`
	AppSHA256 string `json:"app_sha256"`
	// AppCodeSHA256 is CodeDigest of a Mac app; empty for any other program.
	AppCodeSHA256 string `json:"app_code_sha256,omitempty"`
	HelperSHA256  string `json:"helper_sha256"`
	// HelperCodeSHA256 is CodeDigest of a Mac right-ctl; empty for any other.
	HelperCodeSHA256 string   `json:"helper_code_sha256,omitempty"`
	Reset            string   `json:"reset"`
	Baselines        []string `json:"baselines"`
	// Beside are the programs in the app's folder, such as its engine.
	Beside map[string]Program `json:"beside,omitempty"`
	// HelpersEnded counts the processes the app had started, all gone at the close.
	HelpersEnded int `json:"helpers_ended"`
	// Profile is Isolated. A session on a copy of the owner's data, snapshot, is refused.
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

// Program is one program beside the app. Code is its CodeDigest on a Mac.
type Program struct {
	SHA256 string `json:"sha256"`
	Code   string `json:"code_sha256,omitempty"`
}

// Beside lists the other programs in the folder of app.
func Beside(app string) (map[string]Program, error) {
	entries, err := os.ReadDir(filepath.Dir(app))
	if err != nil {
		return nil, err
	}
	found := map[string]Program{}
	for _, entry := range entries {
		path := filepath.Join(filepath.Dir(app), entry.Name())
		if !entry.Type().IsRegular() || entry.Name() == filepath.Base(app) || !isProgram(path) {
			continue
		}
		sum, err := Digest(path)
		if err != nil {
			return nil, err
		}
		one := Program{SHA256: sum}
		if runtime.GOOS == "darwin" {
			one.Code, _ = CodeDigest(path)
		}
		found[entry.Name()] = one
	}
	return found, nil
}

func isProgram(path string) bool {
	f, err := os.Open(path)
	if err != nil {
		return false
	}
	defer f.Close()
	head := make([]byte, 4)
	if _, err := io.ReadFull(f, head); err != nil {
		return false
	}
	for _, magic := range []string{"MZ", "\x7fELF", "\xcf\xfa\xed\xfe", "\xca\xfe\xba\xbe"} {
		if bytes.HasPrefix(head, []byte(magic)) {
			return true
		}
	}
	return false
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
	if err != nil || jsondoc.Check(data) != nil || dec.Decode(&s) != nil {
		return nil, bad
	}
	if err := s.Check(app, reset, pid, tests, passed); err != nil {
		return nil, err
	}
	return &s, nil
}

// possible reports whether the profile, close, restore and reopen can be true together. Only an isolated session has a
// record: one on a copy of the owner's data is never a test run. It is good as a whole, or its separate folder is not proved.
func (s *Session) possible() bool {
	if s.Profile != Isolated {
		return false
	}
	if s.Restore == Separate {
		return s.Close == Closed && s.Reopen == NotRequired
	}
	return s.Restore == Unsuccessful && s.Reopen == NotChecked && (s.Close == Closed || s.Close == Unsuccessful)
}

// Check says whether s is a complete record of the session in which the process pid ran tests, as Read describes.
func (s *Session) Check(app, reset string, pid int, tests, passed []string) error {
	bad := errors.New("no matching session or baseline observation")
	if s.Schema != Schema || s.WorkerPID != pid || pid <= 0 ||
		s.App != app || s.AppPID <= 0 || s.Reset != reset || len(tests) == 0 ||
		!s.possible() {
		return bad
	}
	for _, sum := range []string{s.AppSHA256, s.HelperSHA256} {
		if b, err := hex.DecodeString(sum); err != nil || len(b) != sha256.Size || strings.ToLower(sum) != sum {
			return bad
		}
	}
	for _, sum := range []string{s.AppCodeSHA256, s.HelperCodeSHA256} {
		if b, err := hex.DecodeString(sum); sum != "" && (err != nil || len(b) != sha256.Size || strings.ToLower(sum) != sum) {
			return bad
		}
	}
	seen := map[string]bool{}
	for _, name := range s.Baselines {
		if seen[name] || !slices.Contains(tests, name) {
			return bad
		}
		seen[name] = true
	}
	for _, name := range passed {
		if !seen[name] {
			return bad
		}
	}
	return nil
}
