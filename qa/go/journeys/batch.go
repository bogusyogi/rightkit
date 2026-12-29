package journeys

import (
	"bytes"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/gateoutput"
	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
	"github.com/bogusyogi/rightkit/qa/go/proc"
)

const (
	pending       = "incomplete"
	notRun        = "not-run"
	maxTranscript = 8 << 20
)

// Exclusion keeps an unselected leaf visible without counting a group as a test.
type Exclusion struct {
	ID     string `json:"id"`
	Reason string `json:"reason"`
}

// Attempt describes one process. Test output is never copied to disk.
type Attempt struct {
	Session    *observation.Session `json:"session,omitempty"`
	Program    string               `json:"program"`
	SHA256     string               `json:"sha256"`
	Tests      []string             `json:"tests"`
	StartedAt  time.Time            `json:"started_at"`
	DurationMS int64                `json:"duration_ms"`
	Status     string               `json:"status"`
	Reason     string               `json:"reason,omitempty"`
}

type leaf struct {
	row  int
	test string
}
type batch struct {
	policy  Journey
	program gateoutput.Resolved
	leaves  []leaf
}

func (b batch) accepts(j Journey, p gateoutput.Resolved) bool {
	a := b.policy
	return j.Batch != "" && a.Batch == j.Batch && a.Reset == j.Reset && a.Surface == j.Surface &&
		a.Class == j.Class && a.Tier == j.Tier && a.Go.Dir == j.Go.Dir && slices.Equal(a.Tokens, j.Tokens) &&
		b.program.Path == p.Path && b.program.SHA256 == p.SHA256 && b.program.Workspace == p.Workspace && b.program.Name == p.Name
}

func plan(record gateoutput.Record, commit string, picked []Journey) ([]batch, error) {
	var batches []batch
	programs := map[string]gateoutput.Resolved{}
	for i, j := range picked {
		if j.Go == nil {
			return nil, fmt.Errorf("journey %s has no Go test", j.ID)
		}
		p, exists := programs[j.Go.Output]
		if !exists {
			var err error
			p, err = resolve(record, commit, j.Go.Output)
			if err != nil {
				return nil, fmt.Errorf("journey %s: %w", j.ID, err)
			}
			if err = record.CheckJourneyBuild(p.Workspace); err != nil {
				return nil, fmt.Errorf("journey %s: %w", j.ID, err)
			}
			programs[j.Go.Output] = p
		}
		for _, test := range j.Go.Tests {
			if len(batches) == 0 || !batches[len(batches)-1].accepts(j, p) {
				batches = append(batches, batch{policy: j, program: p})
			}
			b := &batches[len(batches)-1]
			b.leaves = append(b.leaves, leaf{i, test})
		}
	}
	return batches, nil
}

func exclusions(m *Manifest, picked []Journey) []Exclusion {
	selected := map[string]bool{}
	for _, j := range picked {
		selected[j.ID] = true
	}
	var excluded []Exclusion
	for _, j := range m.Journeys {
		if selected[j.ID] || len(j.Members) > 0 {
			continue
		}
		reason := "outside selection"
		switch {
		case j.Declared:
			reason = "declared only"
		case !slices.Contains(j.Platforms, Platform()):
			reason = "unsupported host"
		case slices.Contains(j.Tokens, "focus"):
			reason = "requires foreground"
		case j.Class == "external" || j.Class == "manual" || j.Class == "physical":
			reason = "requires explicit " + j.Class + " selection"
		}
		excluded = append(excluded, Exclusion{j.ID, reason})
	}
	return excluded
}

func digest(data []byte) string {
	sum := sha256.Sum256(data)
	return hex.EncodeToString(sum[:])
}

// Keep the previous incomplete checkpoint until the next one is durable.
func checkpoint(out string, r *Result) error {
	data, err := json.MarshalIndent(r, "", "  ")
	if err != nil {
		return err
	}
	f, err := os.CreateTemp(out, ".pending-")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	_, err = f.Write(append(data, '\n'))
	if err = errors.Join(err, f.Sync(), f.Close()); err != nil {
		return err
	}
	return os.Rename(f.Name(), filepath.Join(out, "result.json"))
}

// digests are the SHA-256 of the app and the right-ctl a desktop session must run. code is the app's without its signature.
type digests struct{ app, code, controller string }

// ran says whether the session ran Gate's app, signed since or not, and Gate's right-ctl.
func (d digests) ran(s *observation.Session) bool {
	return s.HelperSHA256 == d.controller && (s.AppSHA256 == d.app || d.code != "" && s.AppCodeSHA256 == d.code)
}

// underTest finds both in Gate's records when a picked journey drives the desktop. The app must be of the tested commit.
func underTest(records []gateoutput.Record, commit string, programs Programs, picked []Journey) (digests, error) {
	if !slices.ContainsFunc(picked, func(j Journey) bool { return j.Surface == "dev" }) {
		return digests{}, nil
	}
	if programs == (Programs{}) {
		return digests{}, errors.New("a desktop journey needs [programs] in journeys.toml: app and controller, the Gate outputs it runs")
	}
	find := func(output, commit string) (p gateoutput.Resolved, err error) {
		workspace, _, _ := strings.Cut(output, "/")
		for _, r := range records {
			if _, holds := r.Workspaces[workspace]; !holds || commit != "" && r.Commit != commit {
				continue
			}
			p, err = resolve(r, r.Commit, output)
			if err != nil {
				return p, err
			}
			return p, r.CheckJourneyBuild(p.Workspace)
		}
		return p, fmt.Errorf("no --stored record holds the build of %s", workspace)
	}
	app, err := find(programs.App, commit)
	if err != nil {
		return digests{}, fmt.Errorf("programs.app: %w", err)
	}
	controller, err := find(programs.Controller, "")
	if err != nil {
		return digests{}, fmt.Errorf("programs.controller: %w", err)
	}
	under := digests{app: app.SHA256, controller: controller.SHA256}
	if Platform() == "macos" {
		under.code, _ = observation.CodeDigest(app.Path) // Without one only the exact file qualifies.
	}
	return under, nil
}

func execute(root string, stored []string, out string, text []byte, commit string, records []gateoutput.Record, m *Manifest, picked []Journey, stdout, stderr io.Writer) int {
	refuse := func(err error) int { fmt.Fprintln(stderr, "qa-journeys:", err); return 2 }
	record := records[0]
	batches, err := plan(record, commit, picked)
	if err != nil {
		return refuse(err)
	}
	under, err := underTest(records, commit, m.Programs, picked)
	if err != nil {
		return refuse(err)
	}
	if err := checkCheckout(root, stored, record); err != nil {
		return refuse(err)
	}
	exe, err := os.Executable()
	if err != nil {
		return refuse(err)
	}
	runner, err := observation.Digest(exe)
	if err != nil {
		return refuse(err)
	}
	if err = os.Mkdir(out, 0o700); err != nil {
		return refuse(err)
	}
	r := Result{Schema: Schema, App: m.App, Platform: Platform(), Commit: commit, Tree: record.Tree,
		RunnerSHA256: runner, BuildDigest: record.BuildDigest, TestDigest: record.TestDigest, Toolchain: runtime.Version(), RunID: rand.Text(), Host: host(),
		ManifestSHA256: digest(text), StartedAt: time.Now().UTC(), Verdict: pending, Excluded: exclusions(m, picked)}
	for _, j := range picked {
		r.Journeys = append(r.Journeys, Outcome{ID: j.ID, Surface: j.Surface, Tokens: j.Tokens, Batch: j.Batch, Reset: j.Reset,
			Status: notRun, Expected: "all named tests pass and the program closes cleanly", Actual: "not started"})
	}
	save := func() bool {
		if err := checkpoint(out, &r); err != nil {
			fmt.Fprintln(stderr, "qa-journeys: cannot checkpoint:", err)
			return false
		}
		return true
	}
	if !save() {
		return 1
	}
	stop := time.Now().Add(4 * time.Hour)
	for i, b := range batches {
		if time.Until(stop) <= 0 {
			break
		}
		a := Attempt{Program: b.program.Workspace + "/" + b.program.Name, SHA256: b.program.SHA256, Status: pending, StartedAt: time.Now().UTC()}
		for _, l := range b.leaves {
			a.Tests = append(a.Tests, l.test)
			o := &r.Journeys[l.row]
			if o.StartedAt.IsZero() {
				o.StartedAt = a.StartedAt
			}
			o.Program, o.ProgramSHA256 = a.Program, a.SHA256
		}
		r.Programs = append(r.Programs, a)
		if !save() {
			return 1
		}
		results, aborted := runBatch(root, out, m.App, under, i+1, b, &a, min(time.Until(stop), 90*time.Minute))
		a.DurationMS = time.Since(a.StartedAt).Milliseconds()
		r.Programs[i] = a
		for _, l := range b.leaves {
			o := &r.Journeys[l.row]
			t, ok := results[l.test]
			if !ok || t.Test != l.test || !slices.Contains(worstFirst, t.Status) {
				t = TestOutcome{Test: l.test, Status: Missing, Reason: "no complete test report"}
			}
			if len(o.Tests) == 0 || slices.Index(worstFirst, t.Status) < slices.Index(worstFirst, o.Status) ||
				(t.Status == Blocked && o.Status == Blocked && o.Reason == "a test prerequisite was unavailable" && t.Reason != "") {
				o.Status, o.Reason = t.Status, t.Reason
			}
			o.Tests = append(o.Tests, t)
			o.DurationMS = time.Since(o.StartedAt).Milliseconds()
			o.Actual = fmt.Sprintf("%d of %d tests reported, outcome %s", len(o.Tests), len(picked[l.row].Go.Tests), o.Status)
		}
		if !save() {
			return 1
		}
		if aborted {
			break
		}
	}
	r.Verdict = Passed
	// A program that failed after its tests reported does not qualify the run, whatever they reported.
	for _, a := range r.Programs {
		if a.Status != Passed {
			r.Verdict = Failed
			fmt.Fprintln(stdout, strings.TrimSpace(fmt.Sprintf("%-8s program %s  %s", a.Status, a.Program, a.Reason)))
		}
	}
	for i := range r.Journeys {
		o := &r.Journeys[i]
		if len(o.Tests) != len(picked[i].Go.Tests) && o.Status == Passed {
			o.Status, o.Reason = Missing, "not all selected tests ran"
		}
		if o.Status != Passed {
			r.Verdict = Failed
		}
		fmt.Fprintln(stdout, strings.TrimSpace(fmt.Sprintf("%-8s %s  %s", o.Status, o.ID, o.Reason)))
	}
	r.EndedAt = time.Now().UTC()
	if !save() || r.Verdict != Passed {
		return 1
	}
	return 0
}

// The command gives stdout and stderr the same writer, so os/exec serializes writes.
// Drain excess data, fail the run and keep private diagnostic text out of receipts.
type transcript struct {
	progress, cases chan struct{}
	buf             bytes.Buffer
	overflow        bool
	mu              sync.Mutex
	frozen          bool
}

// freeze keeps what is written until now and drains the rest.
func (t *transcript) freeze() {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.frozen = true
}

func (t *transcript) Write(p []byte) (int, error) {
	t.activity(p)
	t.mu.Lock()
	defer t.mu.Unlock()
	if t.frozen {
		return len(p), nil
	}
	n := min(len(p), maxTranscript-t.buf.Len())
	if n < len(p) {
		t.overflow = true
	}
	t.buf.Write(p[:n])
	return len(p), nil
}

func runBatch(root, out, app string, under digests, index int, b batch, a *Attempt, budget time.Duration) (map[string]TestOutcome, bool) {
	tests := map[string]TestOutcome{}
	// Nothing trustworthy was reported, so no test has an outcome. That is no failure of the app.
	abort := func(why string) {
		a.Status, a.Reason = Failed, why
		for _, name := range a.Tests {
			tests[name] = TestOutcome{Test: name, Status: Missing, Reason: why}
		}
	}
	// The tests reported. What failed is the program or its session, so their outcomes stay.
	unqualified := func(why string) { a.Status, a.Reason = Failed, why }
	got, err := observation.Digest(b.program.Path)
	if err != nil || got != b.program.SHA256 {
		abort("stored test program changed before launch")
	} else {
		var buf transcript
		var pattern []string
		for _, name := range a.Tests {
			pattern = append(pattern, regexp.QuoteMeta(name))
		}
		cmd := exec.Command(b.program.Path, "-test.run=^("+strings.Join(pattern, "|")+")$", "-test.v=test2json", "-test.paniconexit0", "-test.parallel=1")
		cmd.Dir = filepath.Join(root, filepath.FromSlash(b.policy.Go.Dir))
		cmd.SysProcAttr = proc.PlainSysProcAttr()
		file, pathErr := sessionPath(out, index, b.policy)
		var runErr error
		var interrupted string
		if pathErr == nil {
			runErr, interrupted = runWorker(cmd, &buf, budget, file, b.policy.Reset)
		}
		if pathErr != nil {
			abort("invalid managed session path")
		} else {
			if interrupted == "" && buf.overflow {
				interrupted = "test transcript exceeded the in-memory limit"
			}
			observed, err := outcomes(buf.buf.Bytes(), a.Tests, runErr, interrupted)
			if observed == nil {
				abort(err.Error())
			} else {
				a.Status = Passed
				tests = observed
				if err != nil {
					unqualified(err.Error())
				}
				for _, t := range tests {
					if t.Status != Passed {
						a.Status = Failed
					}
				}
			}
		}
		// A program that did not end well may still have closed its session. Its record says what became of the data.
		if file != "" && cmd.Process != nil {
			var passed []string
			for _, name := range a.Tests {
				if tests[name].Status == Passed {
					passed = append(passed, name)
				}
			}
			session, err := observation.Read(file, app, b.policy.Reset, cmd.Process.Pid, a.Tests, passed)
			switch {
			case err != nil && a.Reason == "":
				unqualified(err.Error())
			case err != nil:
				unqualified(a.Reason + "; close, restore and reopen are unknown")
			default:
				a.Session = session
				if why := session.Unqualified(); why != "" {
					unqualified(why)
				} else if !under.ran(session) {
					unqualified("the session did not run the app and right-ctl that Gate stored")
				}
			}
		}
	}
	var log strings.Builder
	for _, name := range a.Tests {
		fmt.Fprintf(&log, "%s %s\n", name, tests[name].Status)
	}
	data := []byte(log.String())
	file := fmt.Sprintf("program-%03d.log", index)
	if err := os.WriteFile(filepath.Join(out, file), data, 0o600); err != nil {
		unqualified("cannot persist program observations")
	} else {
		for name, t := range tests {
			t.Log, t.LogSHA256 = file, digest(data)
			tests[name] = t
		}
	}
	return tests, a.Reason != ""
}
