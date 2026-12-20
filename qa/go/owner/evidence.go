package owner

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"os"
	"path/filepath"
	"strconv"
	"strings"
)

// Evidence bundle (evidence.rs): a receipt that names a file without hashing it is a claim, not
// evidence. Every artifact is hashed when recorded, a check may only reference hashed artifacts,
// and the bundle can be re-verified against the filesystem.

// CheckStatus is a check's verdict. Only CheckPassed is a pass. The wire names are fixed:
// "errored", and "missing" for CheckNotRun.
type CheckStatus string

const (
	CheckPassed  CheckStatus = "passed"
	CheckFailed  CheckStatus = "failed"
	CheckSkipped CheckStatus = "skipped"
	CheckErrored CheckStatus = "errored"
	CheckNotRun  CheckStatus = "missing"
)

// IsPass is the single predicate for "this check passed".
func (s CheckStatus) IsPass() bool { return s == CheckPassed }

// RunStatus is the bundle's verdict.
type RunStatus string

const (
	RunRunning RunStatus = "running"
	RunPassed  RunStatus = "passed"
	RunFailed  RunStatus = "failed"
)

// Artifact is a file hashed into the bundle.
type Artifact struct {
	Name       string `json:"name"`
	Path       string `json:"path"`
	SHA256     string `json:"sha256"`
	SizeBytes  uint64 `json:"size_bytes"`
	RecordedAt string `json:"recorded_at"`
}

// Check is one named verdict with its hashed artifacts.
type Check struct {
	Name      string      `json:"name"`
	Status    CheckStatus `json:"status"`
	Details   any         `json:"details,omitempty"`
	Artifacts []string    `json:"artifacts,omitempty"`
}

// Bundle is the evidence.json of a run (schema version 4).
type Bundle struct {
	SchemaVersion uint32    `json:"schemaVersion"`
	App           string    `json:"app"`
	Platform      string    `json:"platform"`
	RunID         string    `json:"runId"`
	StartedAt     string    `json:"startedAt"`
	FinishedAt    *string   `json:"finishedAt,omitempty"`
	Status        RunStatus `json:"status"`
	// Identity says what was tested: config, scenario, binary and source-revision digests.
	Identity  any        `json:"identity"`
	Checks    []Check    `json:"checks"`
	Artifacts []Artifact `json:"artifacts"`
}

// Drift is one artifact that no longer matches the disk.
type Drift struct{ Name, Reason string }

func requireText(value, name string) (string, error) {
	v := strings.TrimSpace(value)
	if v == "" {
		return "", errf("%s is required", name)
	}
	return v, nil
}

func sha256Hex(b []byte) string {
	sum := sha256.Sum256(b)
	return hex.EncodeToString(sum[:])
}

// NewBundle is Bundle::new.
func NewBundle(app, platform, runID string) (*Bundle, error) {
	a, err := requireText(app, "app")
	if err != nil {
		return nil, err
	}
	p, err := requireText(platform, "platform")
	if err != nil {
		return nil, err
	}
	r, err := requireText(runID, "runId")
	if err != nil {
		return nil, err
	}
	return &Bundle{SchemaVersion: 4, App: a, Platform: p, RunID: r, StartedAt: nowISO(), Status: RunRunning,
		Checks: []Check{}, Artifacts: []Artifact{}}, nil
}

func (b *Bundle) requireRunning() error {
	if b.Status != RunRunning {
		return errf("cannot modify a QA evidence bundle after the run has finished")
	}
	return nil
}

// AddArtifact hashes a file into the bundle now, so a later replacement cannot masquerade.
func (b *Bundle) AddArtifact(name, path string) (Artifact, error) {
	if err := b.requireRunning(); err != nil {
		return Artifact{}, err
	}
	name, err := requireText(name, "artifact name")
	if err != nil {
		return Artifact{}, err
	}
	for _, a := range b.Artifacts {
		if a.Name == name {
			return Artifact{}, errf("QA evidence already records an artifact named %s", name)
		}
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return Artifact{}, errf("cannot record QA evidence artifact %s: %s is unreadable (%v)", name, path, err)
	}
	resolved := path
	if r, err := filepath.EvalSymlinks(path); err == nil {
		if abs, err := filepath.Abs(r); err == nil {
			resolved = plainPathText(abs)
		}
	}
	rec := Artifact{Name: name, Path: resolved, SHA256: sha256Hex(data), SizeBytes: uint64(len(data)), RecordedAt: nowISO()}
	b.Artifacts = append(b.Artifacts, rec)
	return rec, nil
}

// AddCheck records a verdict; it may only reference artifacts already hashed.
func (b *Bundle) AddCheck(name string, status CheckStatus, details any, artifacts []string) error {
	if err := b.requireRunning(); err != nil {
		return err
	}
	name, err := requireText(name, "check name")
	if err != nil {
		return err
	}
	var unknown []string
	for _, ref := range artifacts {
		found := false
		for _, a := range b.Artifacts {
			found = found || a.Name == ref
		}
		if !found {
			unknown = append(unknown, ref)
		}
	}
	if len(unknown) > 0 {
		return errf("QA check %s references artifacts that were never hashed: %s", name, strings.Join(unknown, ", "))
	}
	b.Checks = append(b.Checks, Check{Name: name, Status: status, Details: details, Artifacts: append([]string(nil), artifacts...)})
	return nil
}

// SetIdentity binds the receipt to the exact inputs it exercised. A passing receipt without an
// identity is refused at write time.
func (b *Bundle) SetIdentity(identity any) error {
	if err := b.requireRunning(); err != nil {
		return err
	}
	b.Identity = identity
	return nil
}

// Finish ends the run with status.
func (b *Bundle) Finish(status RunStatus) {
	b.Status = status
	t := nowISO()
	b.FinishedAt = &t
}

// Verify re-hashes every artifact; empty means the receipt still describes the disk.
func (b *Bundle) Verify() []Drift {
	var drift []Drift
	for _, a := range b.Artifacts {
		data, err := os.ReadFile(a.Path)
		if err != nil {
			drift = append(drift, Drift{a.Name, "missing at " + a.Path})
			continue
		}
		if h := sha256Hex(data); h != a.SHA256 {
			drift = append(drift, Drift{a.Name, "sha256 " + h + " does not match recorded " + a.SHA256})
		}
	}
	return drift
}

// identityBound is the write-time identity rule: a `config` object with `sha256` and a non-empty
// `scenarios` array.
func identityBound(identity any) bool {
	m, ok := identity.(map[string]any)
	if !ok {
		return false
	}
	cfg, ok := m["config"].(map[string]any)
	if !ok {
		return false
	}
	if _, has := cfg["sha256"]; !has {
		return false
	}
	switch s := m["scenarios"].(type) {
	case []any:
		return len(s) > 0
	case []string:
		return len(s) > 0
	}
	return false
}

// Write is Bundle::write: refuses an unfinished bundle, and a passing one that holds a
// non-passing check, has drifted evidence or is not bound to config and scenario identity.
func (b *Bundle) Write(path string) error {
	if b.Status == RunRunning || b.FinishedAt == nil {
		return errf("refusing to write unfinished QA evidence")
	}
	if b.Status == RunPassed {
		// Skipped checks may sit in a passing run (optional scenarios); failed, errored and
		// never-run checks may not.
		var bad []string
		for _, c := range b.Checks {
			if c.Status != CheckPassed && c.Status != CheckSkipped {
				bad = append(bad, c.Name)
			}
		}
		if len(bad) > 0 {
			return errf("refusing to write a passing QA receipt that contains non-passing checks: %s", strings.Join(bad, ", "))
		}
		if drift := b.Verify(); len(drift) > 0 {
			parts := make([]string, len(drift))
			for i, d := range drift {
				parts[i] = d.Name + " (" + d.Reason + ")"
			}
			return errf("refusing to write a passing QA receipt whose evidence changed: %s", strings.Join(parts, "; "))
		}
		if !fixtureIdentityOK(b.Identity) {
			return errf("refusing to write a QA receipt whose isolated-fixture launch claims installed proof")
		}
		if !identityBound(b.Identity) {
			return errf("refusing to write a passing QA receipt that is not bound to config and scenario identity")
		}
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return &Error{Msg: err.Error(), Cause: err}
	}
	body, err := json.MarshalIndent(b, "", "  ")
	if err != nil {
		return &Error{Msg: err.Error(), Cause: err}
	}
	tmp := strings.TrimSuffix(path, filepath.Ext(path)) + ".tmp-" + strconv.Itoa(os.Getpid())
	if err := os.WriteFile(tmp, body, 0o644); err != nil {
		return &Error{Msg: err.Error(), Cause: err}
	}
	rerr := os.Rename(tmp, path)
	_ = os.Remove(tmp)
	if rerr != nil {
		return &Error{Msg: rerr.Error(), Cause: rerr}
	}
	return nil
}
