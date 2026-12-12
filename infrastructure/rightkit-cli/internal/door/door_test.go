package door

import (
	"bytes"
	"strings"
	"testing"

	"rightkit/internal/testutil"
)

type M2 = map[string]any

func repo(t *testing.T) (string, string) {
	return testutil.Repo(t, map[string]string{"gate.json": "{}\n"})
}

func ran(calls []string, word string) int {
	n := 0
	for _, c := range calls {
		if c == word || strings.HasPrefix(c, word+" ") {
			n++
		}
	}
	return n
}

func classA(failed int) M2 {
	checks := []any{M2{"id": "standard", "status": "pass"}}
	if failed > 0 {
		checks = []any{M2{"id": "standard", "status": "fail", "log": "/logs/standard.log", "tail": "S1 workspace main: 'reads' must name what it reads"}}
	}
	return M2{"status": "x", "checks": checks, "counts": M2{"total": 1, "cached": 0, "ran": 1, "failed": failed}}
}

func job(id, status string, steps ...any) string {
	return testutil.JSON(M2{"job": id, "status": status, "workspace": "main", "steps": steps})
}

func TestCheckIsOneRequestAndTheGatesAnswer(t *testing.T) {
	root, sha := repo(t)
	gate, calls := testutil.Fake(t, testutil.Answer{Args: []string{"run"}, Stdout: testutil.JSON(M2{"status": "pass", "class_a": classA(0)})})
	res, code := Run(Options{Root: root, To: "check", Gate: gate})
	if code != ExitOK || res.Local != "pass" || res.Commit != sha || res.CI != nil {
		t.Fatalf("%+v %d", res, code)
	}
	if c := calls(); len(c) != 1 || !strings.Contains(c[0], "--to check --commit "+sha+" --json") {
		t.Fatalf("one request, naming the commit: %v", c)
	}
}

func TestAFailedClassAStopsEverything(t *testing.T) {
	root, _ := repo(t)
	gate, calls := testutil.Fake(t, testutil.Answer{Args: []string{"run"}, Exit: 1, Stdout: testutil.JSON(M2{"status": "class-a-failed", "class_a": classA(1), "jobs": []any{}})})
	res, code := Run(Options{Root: root, To: "compile", Gate: gate})
	if code != ExitFailed || res.Local != "fail" || !strings.Contains(res.Reason, "nothing was compiled") {
		t.Fatalf("%+v %d", res, code)
	}
	if c := calls(); len(c) != 1 {
		t.Fatalf("nothing is waited for, and nothing else is asked: %v", c)
	}
	var out bytes.Buffer
	Print(&out, res)
	if !strings.Contains(out.String(), "FAIL standard") || !strings.Contains(out.String(), "S1 workspace main") {
		t.Fatalf("the failed check and what it said are shown:\n%s", out.String())
	}
}

func TestCompileWaitsForTheJobsTheGateQueued(t *testing.T) {
	root, _ := repo(t)
	gate, calls := testutil.Fake(t,
		testutil.Answer{Args: []string{"run"}, Stdout: testutil.JSON(M2{"status": "queued", "class_a": classA(0), "jobs": []any{M2{"job": "J1", "workspace": "main"}}})},
		testutil.Answer{Args: []string{"wait", "J1"}},
		testutil.Answer{Args: []string{"status", "J1"}, Stdout: job("J1", "pass", M2{"name": "b:1", "status": "pass",
			"cache": M2{"compiled": 2, "reused": 0, "unexpected": []any{M2{"crate": "serde v1.0.0", "reason": "no reason found"}}}})})
	res, code := Run(Options{Root: root, To: "compile", Gate: gate})
	if code != ExitOK || res.Local != "pass" || len(res.Jobs) != 1 {
		t.Fatalf("%+v %d", res, code)
	}
	if c := calls(); ran(c, "run") != 1 || ran(c, "wait") != 1 || ran(c, "status") != 1 {
		t.Fatalf("asked once, waited once, read once: %v", c)
	}
	// A rebuild nothing accounts for is the gate's to record (against RustRight); here it is shown, and the build stands.
	if len(res.Anomalies) != 1 || !strings.Contains(res.Anomalies[0], "serde") {
		t.Fatalf("the unexpected rebuild is shown and does not fail the build: %+v", res)
	}
}

// An exit code of 0 from `gate run` means "answered", not "passed": a queued job that then fails is a failure.
func TestAQueuedJobThatFailsIsAFailure(t *testing.T) {
	root, _ := repo(t)
	gate, _ := testutil.Fake(t,
		testutil.Answer{Args: []string{"run"}, Stdout: testutil.JSON(M2{"status": "queued", "jobs": []any{M2{"job": "J1"}}})},
		testutil.Answer{Args: []string{"wait"}, Exit: 1},
		testutil.Answer{Args: []string{"status"}, Stdout: job("J1", "fail", M2{"name": "build:1", "status": "fail", "log": "/l"})})
	if res, code := Run(Options{Root: root, To: "compile", Gate: gate}); code != ExitFailed || res.Local != "fail" {
		t.Fatalf("%+v %d", res, code)
	}
}

// The same request already in flight is watched, by the job's name. It is not asked for a second time.
func TestABusyWorkspaceIsWatchedNotAskedAgain(t *testing.T) {
	root, _ := repo(t)
	gate, calls := testutil.Fake(t,
		testutil.Answer{Args: []string{"run"}, Exit: 2, Stdout: testutil.JSON(M2{"status": "busy", "busy": []any{M2{"job": "J7", "workspace": "main", "state": "running"}}})},
		testutil.Answer{Args: []string{"wait", "J7"}},
		testutil.Answer{Args: []string{"status", "J7"}, Stdout: job("J7", "pass")})
	res, code := Run(Options{Root: root, To: "compile", Gate: gate})
	if code != ExitOK || res.Local != "pass" || ran(calls(), "run") != 1 {
		t.Fatalf("%+v %d %v", res, code, calls())
	}
}

func dispatched(status string, extra M2) M2 {
	d := M2{"status": status, "workflow": "gate.yml", "run_id": "R42"}
	for k, v := range extra {
		d[k] = v
	}
	return d
}

// The third command: the local stages passed and CI was started. That is all it says. It never says CI passed.
func TestADispatchIsNeverReportedAsAResult(t *testing.T) {
	root, _ := repo(t)
	gate, _ := testutil.Fake(t, testutil.Answer{Args: []string{"run"}, Stdout: testutil.JSON(M2{"status": "pass", "to": "ci", "class_a": classA(0),
		"job_results": []any{M2{"job": "J1", "status": "pass", "workspace": "main"}}, "dispatch": dispatched("dispatched", nil)})})
	res, code := Run(Options{Root: root, To: "ci", Gate: gate})
	if code != ExitUsage || res.Local != "pass" || res.CI == nil || res.CI.State != "dispatched" || res.CI.Qualified || res.CI.RequestID != "R42" {
		t.Fatalf("%+v %+v %d", res, res.CI, code)
	}
	var out bytes.Buffer
	Print(&out, res)
	text := out.String()
	if !strings.Contains(text, "CI: STARTED, NOT A RESULT") || strings.Contains(text, "CI: pass") || strings.Contains(strings.ToLower(text), "ci passed") || strings.Contains(text, "qualified") {
		t.Fatalf("a dispatch is worded as a start, never as a pass:\n%s", text)
	}
	if !strings.Contains(testutil.JSON(res), `"qualified":false`) {
		t.Fatalf("the JSON answer says in so many words that nothing is qualified by a dispatch: %s", testutil.JSON(res))
	}
}

func TestASecondDispatchOfTheSameCommitIsSaidToBeTheFirst(t *testing.T) {
	root, _ := repo(t)
	gate, _ := testutil.Fake(t, testutil.Answer{Args: []string{"run"}, Stdout: testutil.JSON(M2{"status": "pass", "dispatch": dispatched("dispatched", M2{"reused": true})})})
	res, code := Run(Options{Root: root, To: "ci", Gate: gate})
	if code != ExitUsage || res.CI.State != "already-dispatched" || res.CI.Qualified {
		t.Fatalf("%+v %d", res.CI, code)
	}
}

func TestG16RefusesTimeoutOverOneHour(t *testing.T) {
	root, _ := repo(t)
	gate, calls := testutil.Fake(t)
	res, code := Run(Options{Root: root, To: "compile", TimeoutS: MaxTimeoutS + 1, Gate: gate})
	if code != ExitUsage || res.Local != "refused" || !strings.Contains(res.Reason, "G16") || calls()[0] != "" {
		t.Fatalf("timeout over 60m must be refused without spawning gate: %+v %d %v", res, code, calls())
	}
}

// Whatever stops the dispatch (a private repository, a commit GitHub does not have, an outcome not known), the
// command did not do what was asked, and says so with the gate's reason.
func TestCIThatWasNotStartedFailsTheCommand(t *testing.T) {
	root, _ := repo(t)
	for _, status := range []string{"refused", "pending", "fail"} {
		gate, _ := testutil.Fake(t, testutil.Answer{Args: []string{"run"}, Exit: 1, Stdout: testutil.JSON(M2{"status": status,
			"dispatch": dispatched(status, M2{"reason": "a private repository is not built by CI"})})})
		res, code := Run(Options{Root: root, To: "ci", Gate: gate})
		if code == ExitOK || res.CI.State != "not-dispatched" || !strings.Contains(res.CI.Reason, "private repository") || res.CI.Qualified {
			t.Fatalf("%s: %+v %+v %d", status, res, res.CI, code)
		}
	}
	// Refused before anything ran: the workflow cannot be started at all.
	gate, _ := testutil.Fake(t, testutil.Answer{Args: []string{"run"}, Exit: 1, Stdout: testutil.JSON(M2{"status": "refused", "error": "the CI workflow gate.yml is not in this commit"})})
	res, code := Run(Options{Root: root, To: "ci", Gate: gate})
	if code == ExitOK || res.CI.State != "not-dispatched" || !strings.Contains(res.CI.Reason, "not in this commit") {
		t.Fatalf("%+v %+v %d", res, res.CI, code)
	}
}

func TestALocalFailureStartsNoCI(t *testing.T) {
	root, _ := repo(t)
	gate, _ := testutil.Fake(t, testutil.Answer{Args: []string{"run"}, Exit: 1, Stdout: testutil.JSON(M2{"status": "fail", "to": "ci",
		"job_results": []any{M2{"job": "J1", "status": "fail", "workspace": "main"}}})})
	res, code := Run(Options{Root: root, To: "ci", Gate: gate})
	if code != ExitFailed || res.Local != "fail" || res.CI.State != "not-dispatched" {
		t.Fatalf("%+v %+v %d", res, res.CI, code)
	}
}

// With the gate's service down there is no other way to build: no direct Cargo, no home of the door's own.
func TestWithTheGateDownNothingIsBuilt(t *testing.T) {
	root, _ := repo(t)
	gate, calls := testutil.Fake(t, testutil.Answer{Args: []string{"run"}, Exit: 3, Stderr: "The gate service is not running\n"})
	res, code := Run(Options{Root: root, To: "compile", Gate: gate})
	if code != ExitDown || res.Local != "gate-down" || len(calls()) != 1 {
		t.Fatalf("%+v %d %v", res, code, calls())
	}
	if res, code := Run(Options{Root: root, To: "compile", Gate: "no-such-gate-program"}); code != ExitDown || res.Local != "gate-down" {
		t.Fatalf("a gate that is not installed: %+v %d", res, code)
	}
}

func TestAGateThatDoesNotAnswerInTimeIsNotAskedAgain(t *testing.T) {
	root, _ := repo(t)
	gate, calls := testutil.Fake(t, testutil.Answer{Args: []string{"run"}, Exit: 4, Stderr: "No answer in 600 s\n"})
	if res, code := Run(Options{Root: root, To: "compile", Gate: gate}); code != ExitTimeout || res.Local != "timeout" || len(calls()) != 1 {
		t.Fatalf("%+v %d %v", res, code, calls())
	}
}

func TestABadStepListIsARefusalWithEveryProblem(t *testing.T) {
	root, _ := repo(t)
	gate, _ := testutil.Fake(t, testutil.Answer{Args: []string{"run"}, Exit: 2, Stdout: testutil.JSON(M2{"status": "bad-config", "problems": []any{"checks[0] needs an 'id' and a 'cmd'", "unknown top-level keys: x"}})})
	res, code := Run(Options{Root: root, To: "check", Gate: gate})
	if code != ExitUsage || res.Local != "refused" || !strings.Contains(res.Reason, "needs an 'id'") || !strings.Contains(res.Reason, "unknown top-level keys") {
		t.Fatalf("%+v %d", res, code)
	}
}

// Hosted CI and private cloud builders: the same pipeline in one process, in a home of the run's own.
func TestOneShotIsGateCIAndNeedsAHomeOfItsOwn(t *testing.T) {
	root, sha := repo(t)
	t.Setenv("GITHUB_ACTIONS", "")
	t.Setenv("RIGHTKIT_ALLOW_ONESHOT", "")
	t.Setenv("GATE_HOME", t.TempDir())
	gate, calls := testutil.Fake(t, testutil.Answer{Args: []string{"ci"}, Stdout: testutil.JSON(M2{"status": "queued", "final": "pass", "class_a": classA(0),
		"results": []any{M2{"job": "J1", "status": "pass", "workspace": "main", "steps": []any{M2{"name": "package:1", "status": "pass", "key": "K", "artifacts": "/home/artifacts/K", "sha256": M2{"dist/app": "abc123"}}}}}})})
	if res, code := Run(Options{Root: root, To: "compile", OneShot: true, Gate: gate}); code != ExitUsage || res.Local != "refused" || !strings.Contains(res.Reason, "developer hosts") {
		t.Fatalf("without opt-in on developer host: %+v %d", res, code)
	}
	t.Setenv("RIGHTKIT_ALLOW_ONESHOT", "1")
	t.Setenv("GATE_HOME", "")
	if res, code := Run(Options{Root: root, To: "compile", OneShot: true, Gate: gate}); code != ExitUsage || res.Local != "refused" || !strings.Contains(res.Reason, "GATE_HOME") {
		t.Fatalf("without a home of its own: %+v %d", res, code)
	}
	t.Setenv("GATE_HOME", t.TempDir())
	res, code := Run(Options{Root: root, To: "package", OneShot: true, Gate: gate})
	if code != ExitOK || res.Local != "pass" || len(res.Outputs) != 1 || res.Outputs[0].Dir != "/home/artifacts/K" || res.Outputs[0].Key != "K" || res.Outputs[0].Sha256["dist/app"] != "abc123" {
		t.Fatalf("%+v %d", res, code)
	}
	if c := calls(); len(c) != 1 || !strings.HasPrefix(c[0], "ci "+root+" --to package --commit "+sha) {
		t.Fatalf("one `gate ci`: %v", c)
	}
}

// RR-1 (rustright fbd696b0): cached workspaces return stored: { <ws>: [{step, class, folder, sha256}] }.
func TestStoredOutputsFromCachedWorkspaceAreParsedWithDigests(t *testing.T) {
	root, _ := repo(t)
	gate, _ := testutil.Fake(t, testutil.Answer{Args: []string{"run"}, Stdout: testutil.JSON(M2{
		"status": "pass", "cached": []any{"main"}, "jobs": []any{},
		"stored": M2{
			"main": []any{
				M2{"step": "package:1", "class": "package", "folder": "/home/artifacts/KEY99", "sha256": M2{"dist/tool": "deadbeef"}},
			},
		},
	})})
	res, code := Run(Options{Root: root, To: "package", Gate: gate})
	if code != ExitOK || res.Local != "pass" || len(res.Outputs) != 1 {
		t.Fatalf("%+v %d", res, code)
	}
	o := res.Outputs[0]
	if o.Workspace != "main" || o.Step != "package:1" || o.Class != "package" || o.Key != "KEY99" || o.Dir != "/home/artifacts/KEY99" || o.Sha256["dist/tool"] != "deadbeef" {
		t.Fatalf("unexpected stored output: %+v", o)
	}
}

func TestOneShotFailureIsAFailure(t *testing.T) {
	root, _ := repo(t)
	t.Setenv("RIGHTKIT_ALLOW_ONESHOT", "1")
	t.Setenv("GATE_HOME", t.TempDir())
	gate, _ := testutil.Fake(t, testutil.Answer{Args: []string{"ci"}, Exit: 1, Stdout: testutil.JSON(M2{"status": "class-a-failed", "final": "fail", "class_a": classA(1), "results": []any{}})})
	if res, code := Run(Options{Root: root, To: "compile", OneShot: true, Gate: gate}); code != ExitFailed || res.Local != "fail" {
		t.Fatalf("%+v %d", res, code)
	}
}

func TestARevisionThatIsNotACommitIsRefusedBeforeTheGateIsAsked(t *testing.T) {
	root, _ := repo(t)
	gate, calls := testutil.Fake(t)
	if res, code := Run(Options{Root: root, To: "check", Commit: "no-such-branch", Gate: gate}); code != ExitUsage || res.Local != "refused" || calls()[0] != "" {
		t.Fatalf("%+v %d %v", res, code, calls())
	}
}
