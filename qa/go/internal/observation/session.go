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
	Schema   = "rightkit.journey-session/1"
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
	Close         string   `json:"close"`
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

func Read(file, app, reset string, pid int, tests []string) (*Session, error) {
	bad := errors.New("no matching session, baseline or verified cleanup observation")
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
		s.App != app || s.AppPID <= 0 || s.Reset != reset || (s.Close != "restored" && s.Close != "isolated") || len(tests) == 0 {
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
	want, got := slices.Clone(tests), slices.Clone(s.Baselines)
	slices.Sort(want)
	slices.Sort(got)
	if !slices.Equal(want, got) {
		return nil, bad
	}
	return &s, nil
}
