package owner

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"hash/fnv"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
)

// TB is the part of *testing.T a scenario uses.
type TB interface {
	Helper()
	Errorf(format string, args ...any)
	Fatalf(format string, args ...any)
	Logf(format string, args ...any)
	Failed() bool
}

// Outcome is the result of one scenario: it ran, or it was skipped with a reason.
type Outcome struct {
	Skipped bool
	Reason  string
}

// RequireRan is Outcome::require_ran: a skipped scenario fails the test.
func (o Outcome) RequireRan(t TB) {
	t.Helper()
	if o.Skipped {
		t.Fatalf("the scenario did not run: %s", o.Reason)
	}
}

// Harness runs scenarios (harness.rs Harness, minimal). Evidence bundles, the snapshot arm and
// the cross-process run lock are not ported; a live-app journey supplies the snapshot and
// installed-location checks through Guards.
type Harness struct {
	App  string
	Root string // the app root, for `file:` requirements
	// Tiers is the selected tiers, comma separated; "" selects "fast".
	Tiers    string
	Settings map[string]string
	// ScratchRoot holds scratch directories; EvidenceRoot holds each scenario's directory.
	ScratchRoot  string
	EvidenceRoot string

	// The fields below are optional and zero by default, which keeps the behaviour above.
	//
	// LockDir, when set, makes every scenario take the run lock (with_run_lock) for up to
	// LockTimeout. WriteEvidence makes every scenario write its hashed evidence.json under its
	// directory and a line of summary.jsonl under EvidenceRoot. Identity is extra identity bound
	// into every bundle (WithIdentityFile). LogPrefix is the log line prefix, default "[qa]".
	LockDir       string
	LockTimeout   time.Duration
	WriteEvidence bool
	Identity      map[string]any
	LogPrefix     string

	// snap is the snapshot this harness armed (LiveHarness); copies of the Harness share it.
	snap *Armed
}

// Restore restores the snapshot this harness armed (LiveHarness) and verifies it against the
// manifest; call it when the run ends (`defer h.Restore()`). A harness that armed none (a runner
// armed one, MarkerEnv) returns a zero report. A failed restore keeps the marker: the next
// ArmSnapshot or rightkit-qa start restores it, so the run is not a pass.
func (h Harness) Restore() (RestoreReport, error) {
	if h.snap == nil {
		return RestoreReport{}, nil
	}
	return h.snap.Restore()
}

// SnapshotMarkerPath is the restore marker of the snapshot this harness armed, "" when it armed
// none.
func (h Harness) SnapshotMarkerPath() string {
	if h.snap == nil {
		return ""
	}
	return h.snap.MarkerPath()
}

// liveArming is what live_harness reads and does to protect the real data, so a test can fake it.
type liveArming struct {
	required func() error
	load     func(path string) (QaConfig, error)
	declared func(SnapshotConfig, []string) error
	arm      func(app string, cfg SnapshotConfig) (*Armed, error)
}

func defaultLiveArming() liveArming {
	return liveArming{
		// An armed snapshot is no way in either: the app would still run on the owner's data.
		required: func() error { return errOwnerData },
		load:     LoadQaConfig,
		declared: func(SnapshotConfig, []string) error { return errOwnerData },
		arm:      func(app string, cfg SnapshotConfig) (*Armed, error) { return ArmSnapshot(app, cfg, "") },
	}
}

// LiveHarness is live_app::live_harness: a harness for config whose scratch and evidence live
// under scratchRoot, that takes the run lock (cfg.LockPath, cfg.LockTimeout) and writes evidence
// bundles. QA runs on the owner's real data, so unless a snapshot is already armed (RequireArmed:
// in this process, or a runner's marker in RIGHTKIT_QA_SNAPSHOT_MARKER, fully validated) it arms
// one from the QA config's [snapshot] after AssertDeclaredRoots(cfg.ExtraRoots), and panics as the
// Rust harness does when it cannot (no config, no [snapshot], an undeclared root, the app is
// running, the copy does not verify). An armed snapshot is restored by Harness.Restore; the binary
// digest is bound with WithIdentityFile.
func LiveHarness(cfg LiveAppConfig, scratchRoot string, settings map[string]string) Harness {
	h, err := liveHarness(cfg, scratchRoot, settings, defaultLiveArming())
	if err != nil {
		panic(err.Error())
	}
	return h
}

func liveHarness(cfg LiveAppConfig, scratchRoot string, settings map[string]string, a liveArming) (Harness, error) {
	h := Harness{
		App:           cfg.App,
		Root:          cfg.Root,
		Settings:      settings,
		ScratchRoot:   scratchRoot,
		EvidenceRoot:  filepath.Join(scratchRoot, "evidence"),
		LockDir:       cfg.LockPath,
		LockTimeout:   cfg.LockTimeout,
		WriteEvidence: true,
	}
	if a.required() == nil {
		// A runner (or this process) already armed one: arming a second would collide with its
		// restore marker.
		return h, nil
	}
	name := cfg.QAConfig
	if name == "" {
		name = "rightkit-qa.toml"
	}
	qa, err := a.load(filepath.Join(cfg.Root, name))
	if err != nil {
		return h, errf("load the QA config: %v", err)
	}
	snapshot, err := qa.RequireSnapshot()
	if err != nil {
		return h, errf("the QA config declares [snapshot]: %v", err)
	}
	if err := a.declared(snapshot, cfg.ExtraRoots); err != nil {
		return h, err
	}
	armed, err := a.arm(cfg.App, snapshot)
	if err != nil {
		return h, errf("cannot snapshot the real data: %v", err)
	}
	h.snap = armed
	return h, nil
}

// WithIdentityFile is Harness::with_identity_file: hash the binary under test into the identity
// as binaries.<label>. It refuses a binary under an installed-apps location unless installed-QA
// mode is on (RefuseInstalled with productDirs). It returns a copy.
func (h Harness) WithIdentityFile(label, path string, productDirs []string) (Harness, error) {
	if err := RefuseInstalled(path, "binary under test", productDirs); err != nil {
		return h, err
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return h, &Error{Msg: err.Error(), Cause: err}
	}
	id := map[string]any{}
	for k, v := range h.Identity {
		id[k] = v
	}
	bins := map[string]any{}
	if old, ok := id["binaries"].(map[string]any); ok {
		for k, v := range old {
			bins[k] = v
		}
	}
	bins[label] = map[string]any{"path": path, "sha256": sha256Hex(data)}
	id["binaries"] = bins
	h.Identity = id
	return h, nil
}

func (h Harness) prefix() string {
	if h.LogPrefix != "" {
		return h.LogPrefix
	}
	return "[qa]"
}

// finish is Harness::finish: log the verdict, write the bundle and append the summary line. It
// does nothing unless WriteEvidence is set.
func (h Harness) finish(t TB, name, tier, dir string, status CheckStatus, reason string, notes []string, arts map[string]string, started time.Time) {
	if !h.WriteEvidence {
		return
	}
	ms := time.Since(started).Milliseconds()
	word := map[CheckStatus]string{CheckPassed: "PASS", CheckSkipped: "SKIP", CheckFailed: "FAIL", CheckErrored: "ERROR", CheckNotRun: "NOTRUN"}[status]
	if reason != "" {
		t.Logf("%s %s %s: %s", h.prefix(), word, name, reason)
	} else {
		t.Logf("%s %s %s (%d ms)", h.prefix(), word, name, ms)
	}
	details := map[string]any{"ms": ms, "tier": tier}
	switch status {
	case CheckSkipped:
		details["reason"] = reason
	case CheckFailed, CheckErrored:
		details["error"] = reason
	}
	// A gate skip (notes == nil) carries only its reason; a scenario that ran carries its notes.
	if notes != nil {
		details["notes"] = notes
	}
	evidence := filepath.Join(dir, "evidence.json")
	written := h.writeBundle(name, status, details, arts, evidence)
	if written != nil {
		t.Logf("%s evidence for %s not written: %v", h.prefix(), name, written)
	}
	line := map[string]any{"name": name, "tier": tier, "status": status, "reason": nil, "ms": ms, "evidence": nil}
	if reason != "" && status != CheckPassed {
		line["reason"] = reason
	}
	if written == nil {
		line["evidence"] = evidence
	}
	if body, err := json.Marshal(line); err == nil {
		_ = os.MkdirAll(h.EvidenceRoot, 0o755)
		if f, err := os.OpenFile(filepath.Join(h.EvidenceRoot, "summary.jsonl"), os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o644); err == nil {
			_, _ = f.Write(append(body, '\n'))
			_ = f.Close()
		}
	}
}

func (h Harness) writeBundle(name string, status CheckStatus, details map[string]any, arts map[string]string, out string) error {
	b, err := NewBundle(h.App, runtime.GOOS, strconv.Itoa(os.Getpid())+"-"+newUUID())
	if err != nil {
		return err
	}
	var names []string
	var problems []string
	keys := make([]string, 0, len(arts))
	for k := range arts {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, n := range keys {
		if _, err := b.AddArtifact(n, arts[n]); err != nil {
			problems = append(problems, err.Error())
		} else {
			names = append(names, n)
		}
	}
	identity := map[string]any{}
	for k, v := range h.Identity {
		identity[k] = v
	}
	if _, has := identity["config"]; !has {
		digest := sha256Hex(nil)
		identity["config"] = map[string]any{"sha256": digest, "settings": nil}
	}
	if l, ok := identity["launch"].(map[string]any); ok {
		details["launch_kind"] = l["kind"]
	}
	identity["scenarios"] = []any{name}
	identity["tiers"] = h.selectedTiers()
	if err := b.SetIdentity(identity); err != nil {
		return err
	}
	if len(problems) > 0 {
		details["artifact_errors"] = problems
		// An artifact that could not be hashed downgrades a pass: the receipt would be a claim.
		if status == CheckPassed {
			status = CheckFailed
		}
	}
	if err := b.AddCheck(name, status, details, names); err != nil {
		return err
	}
	if status == CheckPassed || status == CheckSkipped {
		b.Finish(RunPassed)
	} else {
		b.Finish(RunFailed)
	}
	return b.Write(out)
}

func (h Harness) selectedTiers() string {
	if strings.TrimSpace(h.Tiers) != "" {
		return h.Tiers
	}
	return "fast"
}

// lookup answers `env:` requirements and Scenario.Setting: the environment first, then the
// settings (a non-empty value only).
func (h Harness) lookup(key string) (string, bool) {
	if v := os.Getenv(key); v != "" {
		return v, true
	}
	if v, ok := h.Settings[key]; ok && v != "" {
		return v, true
	}
	return "", false
}

// TierSelected is scenario::tier_selected: "all" selects everything; otherwise one of the
// scenario's comma-separated tiers must be selected.
func TierSelected(scenarioTier, selected string) bool {
	sel := map[string]bool{}
	for _, s := range strings.Split(selected, ",") {
		sel[strings.TrimSpace(s)] = true
	}
	if sel["all"] {
		return true
	}
	for _, t := range strings.Split(scenarioTier, ",") {
		if sel[strings.TrimSpace(t)] {
			return true
		}
	}
	return false
}

func canonicalPlatform(value string) (string, bool) {
	switch value {
	case "darwin", "macos":
		return "darwin", true
	case "windows":
		return "windows", true
	case "linux":
		return "linux", true
	}
	return "", false
}

// PlatformMismatch is scenario::platform_mismatch: the reason when a `platform:<os>` requirement
// names a known OS other than the host's; "" otherwise.
func PlatformMismatch(requires []string) string {
	for _, r := range requires {
		kind, value, ok := strings.Cut(r, ":")
		if !ok || kind != "platform" {
			continue
		}
		wanted, known := canonicalPlatform(value)
		if known && wanted != runtime.GOOS {
			return "platform is not " + value
		}
	}
	return ""
}

// Unmet is scenario::unmet_requirement_with: the first requirement not met, "" when all are.
// Kinds: env:NAME, file:path (relative to the app root or absolute), cmd:program (on PATH or a
// path), platform:darwin|macos|windows|linux.
func (h Harness) Unmet(requires []string) string {
	for _, r := range requires {
		kind, value, _ := strings.Cut(r, ":")
		switch kind {
		case "env":
			if _, ok := h.lookup(value); !ok {
				return "missing env " + value
			}
		case "file":
			_, e1 := os.Stat(filepath.Join(h.Root, value))
			_, e2 := os.Stat(value)
			if e1 != nil && e2 != nil {
				return "missing file " + value
			}
		case "cmd":
			if _, err := exec.LookPath(value); err != nil {
				return "missing command " + value
			}
		case "platform":
			wanted, known := canonicalPlatform(value)
			if !known {
				return fmt.Sprintf("unknown platform '%s' (expected darwin, macos, windows or linux)", value)
			}
			if wanted != runtime.GOOS {
				return "platform is not " + value
			}
		default:
			return fmt.Sprintf("unknown requirement kind '%s'", kind)
		}
	}
	return ""
}

// Slug is a filesystem-safe name with a hash suffix that keeps it unique. The suffix is FNV-1a,
// not the Rust hash, so evidence directory names differ from the Rust harness's.
func Slug(name string) string {
	var b strings.Builder
	dash := true
	for _, r := range strings.ToLower(name) {
		if r >= 'a' && r <= 'z' || r >= '0' && r <= '9' {
			b.WriteRune(r)
			dash = false
		} else if !dash {
			b.WriteByte('-')
			dash = true
		}
	}
	base := strings.Trim(b.String(), "-")
	if len(base) > 40 {
		base = strings.TrimRight(base[:40], "-")
	}
	h := fnv.New32a()
	_, _ = h.Write([]byte(name))
	return fmt.Sprintf("%s-%08x", base, h.Sum32())
}

func newID8() string {
	var b [4]byte
	_, _ = rand.Read(b[:])
	return hex.EncodeToString(b[:])
}

// Scenario is the handle a scenario body receives (harness.rs Scenario).
type Scenario struct {
	name, tier  string
	dir         string
	tracker     *Tracker
	harness     Harness
	scratchRoot string

	mu        sync.Mutex
	artifacts map[string]string
	notes     []string
	skipped   string
	scratches []string
}

// Name is the scenario name; Tier its tier.
func (s *Scenario) Name() string { return s.name }
func (s *Scenario) Tier() string { return s.tier }

// Dir is the scenario's evidence directory.
func (s *Scenario) Dir() string { return s.dir }

// Tracker is where every process the scenario starts is registered.
func (s *Scenario) Tracker() *Tracker { return s.tracker }

// Setting is Settings::get: the environment first, then the harness settings.
func (s *Scenario) Setting(key string) (string, bool) { return s.harness.lookup(key) }

// Skip marks the scenario skipped from inside; return from the body afterwards.
func (s *Scenario) Skip(reason string) {
	s.mu.Lock()
	s.skipped = reason
	s.mu.Unlock()
}

// Keep records a produced file.
func (s *Scenario) Keep(name, path string) {
	s.mu.Lock()
	s.artifacts[name] = path
	s.mu.Unlock()
}

// Note records a message with the scenario.
func (s *Scenario) Note(msg string) {
	s.mu.Lock()
	s.notes = append(s.notes, msg)
	s.mu.Unlock()
}

// Scratch is Scenario::scratch: a fresh directory inside the run's scratch root, removed when
// the scenario passes or skips and kept on failure.
func (s *Scenario) Scratch(label string) string {
	d := filepath.Join(s.scratchRoot, "rkqa-"+Slug(label)+"-"+newID8())
	_ = os.MkdirAll(d, 0o755)
	if resolved, err := filepath.EvalSymlinks(d); err == nil {
		d = strings.TrimPrefix(resolved, `\\?\`)
	}
	s.mu.Lock()
	s.scratches = append(s.scratches, d)
	s.mu.Unlock()
	return d
}

// RunScenario is Harness::scenario: skip for another platform, an unselected tier or an unmet
// requirement; otherwise run body with a fresh Scenario. A scenario that fails (the body
// fails t) has its processes killed and its scratch kept; one that passes must leave no process.
func (h Harness) RunScenario(t TB, name, tier string, requires []string, body func(sc *Scenario)) Outcome {
	t.Helper()
	started := time.Now()
	dir := filepath.Join(h.EvidenceRoot, Slug(name))
	gate := func(reason string) Outcome {
		h.finish(t, name, tier, dir, CheckSkipped, reason, nil, nil, started)
		return Outcome{Skipped: true, Reason: reason}
	}
	// A scenario for another OS reports that reason whatever else would skip it.
	if reason := PlatformMismatch(requires); reason != "" {
		return gate(reason)
	}
	if selected := h.selectedTiers(); !TierSelected(tier, selected) {
		return gate(fmt.Sprintf("tier %s not selected (selected: %s)", tier, selected))
	}
	if reason := h.Unmet(requires); reason != "" {
		return gate(reason)
	}
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatalf("cannot create evidence dir %s: %v", dir, err)
	}
	var lock *RunLock
	if h.LockDir != "" {
		l, err := AcquireRunLock(h.LockDir, h.App+":"+name, LockOptions{
			Timeout: h.LockTimeout, Stale: DefaultLockOptions().Stale, Poll: DefaultLockOptions().Poll})
		if err != nil {
			msg := "run lock: " + err.Error()
			h.finish(t, name, tier, dir, CheckFailed, msg, nil, nil, started)
			t.Fatalf("%s", msg)
			return Outcome{}
		}
		lock = l
	}
	scratchRoot := h.ScratchRoot
	if scratchRoot == "" {
		scratchRoot = os.TempDir()
	}
	sc := &Scenario{
		name: name, tier: tier, dir: dir, tracker: NewTracker(),
		harness: h, scratchRoot: scratchRoot, artifacts: map[string]string{},
	}
	if err := snapMarkStarted(); err != nil {
		lock.Release()
		t.Fatalf("record in the snapshot that the run started: %v", err)
	}
	finished := false
	defer func() {
		status, reason := CheckPassed, ""
		var clean []string
		switch {
		case !finished || t.Failed():
			sc.tracker.KillAll()
			status, reason = CheckFailed, "the scenario body failed"
		default:
			if err := sc.tracker.AssertNoOrphans(); err != nil {
				t.Errorf("%v", err)
				status, reason = CheckFailed, err.Error()
			} else {
				sc.mu.Lock()
				clean = append(clean, sc.scratches...)
				skip := sc.skipped
				sc.mu.Unlock()
				if skip != "" {
					status, reason = CheckSkipped, skip
				}
			}
		}
		lock.Release() // the lock is released before the evidence is written, as in Rust
		sc.mu.Lock()
		notes := append([]string{}, sc.notes...)
		arts := make(map[string]string, len(sc.artifacts))
		for k, v := range sc.artifacts {
			arts[k] = v
		}
		sc.mu.Unlock()
		h.finish(t, name, tier, dir, status, reason, notes, arts, started)
		// Scratch is removed once the scenario passes or skips, after its artifacts were hashed;
		// a scratch directory that holds a kept artifact stays.
	scratch:
		for _, d := range clean {
			for _, p := range arts {
				if strings.HasPrefix(p, d) {
					continue scratch
				}
			}
			_ = os.RemoveAll(d)
		}
	}()
	body(sc)
	finished = true
	sc.mu.Lock()
	reason := sc.skipped
	sc.mu.Unlock()
	if reason != "" {
		return Outcome{Skipped: true, Reason: reason}
	}
	return Outcome{}
}
