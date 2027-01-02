package journeys

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
	"github.com/bogusyogi/rightkit/qa/go/proc"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"

	"crypto/sha256"
)

// The made-up journeys: this test program, started again by the runner, with the switch set. Without the switch they do nothing.
const madeUp = "QA_JOURNEYS_MADE_UP"

func TestSafeReasons(t *testing.T) {
	for _, tc := range []struct{ input, want string }{
		{"BLOCKED: the previous session has no verified baseline or cleanup", "the previous session has no verified baseline or cleanup"},
		{"blocked: the engine's data root is not the disposable folder; nothing was written", "the engine's data root is not the disposable folder; nothing was written"},
		{"BLOCKED: the engine's data root is not the disposable folder; nothing was written /private/secret", ""},
		{"BLOCKED: password=secret", ""},
		{"--- PASS: TestOther (0.00s)", ""},
	} {
		if got := safeBlockedReason(tc.input); got != tc.want {
			t.Errorf("safeBlockedReason(%q) = %q, want %q", tc.input, got, tc.want)
		}
	}
}

func TestReconcileRequiresNamedControlEvents(t *testing.T) {
	for _, log := range []string{
		"=== RUN   TestOne\n--- PASS: TestOne (0.00s)\nPASS\n",
		"\x16=== RUN   TestOther\n\x16--- PASS: TestOther (0.00s)\n\x16PASS\n",
		"\x16=== RUN   TestOne\n\x16--- PASS: TestOther (0.00s)\n\x16PASS\n",
		"\x16=== RUN   TestOne\n\x16--- SKIP: TestOne (0.00s)\n\x16--- PASS: TestOne (0.00s)\n\x16PASS\n",
	} {
		if _, err := reconcile([]byte(log), []string{"TestOne"}, nil); err == nil {
			t.Errorf("accepted invalid events: %q", log)
		}
	}
}

func TestMadeUpSafeBlocked(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Fatal("BLOCKED: the previous session has no verified baseline or cleanup")
	}
}

func TestMadeUpSensitiveBlocked(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Skip("BLOCKED: password=secret")
	}
}

func TestMadeUpSafeBlockedSkip(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Skip("BLOCKED: the engine's data root is not the disposable folder; nothing was written")
	}
}

func TestMadeUpPass(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		// The runner starts a journey in its package's folder.
		if _, err := os.Stat("made_up_test.go"); err != nil {
			t.Fatal(err)
		}
		t.Run("part", func(t *testing.T) {})
	}
}

func TestMadeUpFail(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		fmt.Println("--- PASS: TestMadeUpFail (0.00s)")
		t.Fatal("made up")
	}
}

func TestMadeUpBlocked(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Fatal("BLOCKED: made up")
	}
}

func TestMadeUpFailThenBlocked(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Error("the app is wrong")
		t.Fatal("BLOCKED: made up")
	}
}

func TestMadeUpBlockedPart(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Run("part", func(t *testing.T) { t.Fatal("BLOCKED: made up") })
	}
}

func TestMadeUpSaysBlocked(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Fatal("the window shows: Sync blocked: no network")
	}
}

func TestMadeUpBlockedThenPanic(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Cleanup(func() { panic("the clean-up failed") })
		t.Fatal("BLOCKED: made up")
	}
}

func TestMadeUpBlockedThenExit(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Cleanup(func() { os.Exit(3) })
		t.Fatal("BLOCKED: made up")
	}
}

func TestMadeUpBlockedPartThenExit(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Run("part", func(t *testing.T) { t.Fatal("BLOCKED: made up") })
		os.Exit(1)
	}
}

func TestMadeUpSilentFailBesideBlocked(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Run("silent", func(t *testing.T) { t.Log("the app is wrong"); t.FailNow() })
		t.Run("blocked", func(t *testing.T) { t.Fatal("BLOCKED: made up") })
	}
}

func TestMadeUpLogThenSkip(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Log("blocked: no")
		t.Skip("no microphone")
	}
}

func TestMadeUpBlockedSkip(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Skip("blocked: made up")
	}
}

func TestMadeUpSkip(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Skip("made up")
	}
}

func TestMadeUpSkippedPart(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		t.Run("part", func(t *testing.T) { t.Skip("made up") })
	}
}

func TestMadeUpCrash(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		os.Exit(3)
	}
}

func TestMadeUpQuietExit(t *testing.T) {
	if os.Getenv(madeUp) != "" {
		os.Exit(0)
	}
}

// The made-up desktop session: what the tester would write, from the values the parent test sets.
const madeUpClose, madeUpApp, madeUpHelper, madeUpTests = "QA_JOURNEYS_MADE_UP_CLOSE", "QA_JOURNEYS_MADE_UP_APP", "QA_JOURNEYS_MADE_UP_HELPER", "QA_JOURNEYS_MADE_UP_TESTS"

func madeUpSession(t *testing.T) {
	if os.Getenv(madeUp) == "" {
		t.Skip("made up")
	}
	s := observation.Session{Schema: observation.Schema, App: "made-up", WorkerPID: os.Getpid(), AppPID: 1, AppSHA256: os.Getenv(madeUpApp),
		HelperSHA256: os.Getenv(madeUpHelper), Reset: os.Getenv(observation.ResetEnv), Baselines: strings.Split(os.Getenv(madeUpTests), ","), Profile: observation.Isolated, Close: observation.Closed,
		Restore: os.Getenv(madeUpClose), Reopen: observation.NotRequired}
	if s.Restore != observation.Separate {
		s.Reopen = observation.NotChecked
	}
	if err := s.Write(os.Getenv(observation.FileEnv)); err != nil {
		t.Fatal(err)
	}
}

func TestMadeUpSessionPass(t *testing.T) { madeUpSession(t) }
func TestMadeUpSessionFail(t *testing.T) {
	if os.Getenv(madeUp) == "" {
		t.Skip("made up")
	}
	t.Error("the app is wrong")
}

type fixture struct{ root, stored, out, commit string }

// app makes an app folder with journeys.toml and the gate's record of this test program.
func app(t *testing.T, manifest string) fixture {
	t.Helper()
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	program, err := os.ReadFile(exe)
	if err != nil {
		t.Fatal(err)
	}
	source, err := os.ReadFile("journeys_test.go")
	if err != nil {
		t.Fatal(err)
	}
	f := fixture{root: t.TempDir()}
	evidence := t.TempDir()
	f.stored, f.out = filepath.Join(evidence, "stored.json"), filepath.Join(evidence, "out")
	// The gate names a Windows program with .exe.
	bin, name := filepath.Join(f.root, "bin"), "made-up"
	if Platform() == "windows" {
		name += ".exe"
	}
	for _, dir := range []string{bin, filepath.Join(f.root, "qa")} {
		if err := os.Mkdir(dir, 0o700); err != nil {
			t.Fatal(err)
		}
	}
	for file, data := range map[string][]byte{filepath.Join(bin, name): program,
		filepath.Join(f.root, "qa", "made_up_test.go"): source, filepath.Join(f.root, "journeys.toml"): []byte(manifest)} {
		if err := os.WriteFile(file, data, 0o700); err != nil {
			t.Fatal(err)
		}
	}
	git := func(args ...string) string {
		cmd := exec.Command("git", args...)
		cmd.Dir = f.root
		cmd.SysProcAttr = proc.PlainSysProcAttr()
		data, err := cmd.Output()
		if err != nil {
			t.Fatalf("prepare source for %s: %v", args[0], err)
		}
		return strings.TrimSpace(string(data))
	}
	git("init", "--quiet")
	git("add", "--", "journeys.toml", "qa")
	// The stored binary is a build output, separate from the source tree.
	if err := os.WriteFile(filepath.Join(f.root, ".git", "info", "exclude"), []byte("/bin/\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	git("-c", "user.name=Fixture", "-c", "user.email=journey@example.invalid", "commit", "-qm", "Journey fixture")
	f.commit = git("rev-parse", "HEAD")
	tree := git("rev-parse", "HEAD^{tree}")
	record, err := json.Marshal(map[string]any{"commit": f.commit, "to": "build", "class_a": "pass", "status": "pass", "build_digest": strings.Repeat("b", 64), "test_digest": strings.Repeat("c", 64), "build_status": "pass",
		"tests_status": "pass", "tree": tree, "workspaces": map[string]any{"made-app": storedPrograms(bin, "made-up-dev"), "made-tools": storedPrograms(bin, "right-ctl"), "qa-go": map[string]any{"build_status": "pass", "not_stored": []string{}, "stored": []any{map[string]any{
			"step": "build:1", "class": "build", "folder": bin, "sha256": map[string]string{name: fmt.Sprintf("%x", sha256.Sum256(program))}}}}}})
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(f.stored, record, 0o600); err != nil {
		t.Fatal(err)
	}
	return f
}

// storedPrograms is one workspace of the gate's record whose build stored the named programs; each file holds its own name.
func storedPrograms(bin string, names ...string) map[string]any {
	sums := map[string]string{}
	for _, name := range names {
		if Platform() == "windows" {
			name += ".exe"
		}
		if err := os.WriteFile(filepath.Join(bin, name), []byte(name), 0o700); err != nil {
			panic(err)
		}
		sums[name] = programSum(name)
	}
	return map[string]any{"build_status": "pass", "not_stored": []string{}, "stored": []any{map[string]any{
		"step": "build:1", "class": "build", "folder": bin, "sha256": sums}}}
}

func programSum(name string) string {
	if Platform() == "windows" && !strings.HasSuffix(name, ".exe") {
		name += ".exe"
	}
	return fmt.Sprintf("%x", sha256.Sum256([]byte(name)))
}

const head = "version = 1\napp = \"made-up\"\n"
const programs = "[programs]\napp = \"made-app/made-up-dev\"\ncontroller = \"made-tools/right-ctl\"\n"

func entry(id, more string) string {
	return fmt.Sprintf("[[journey]]\nid = %q\ntitle = \"made up\"\nplatforms = [\"macos\", \"windows\", \"linux\"]\nrelease_critical = true\n%s\n", id, more)
}

func goEntry(id, test string) string {
	return entry(id, fmt.Sprintf("go = { output = \"qa-go/made-up\", dir = \"qa\", test = %q }", test))
}

func (f fixture) run(more ...string) (int, string) {
	var out, errs bytes.Buffer
	code := Main(append([]string{"run", "--root", f.root, "--commit", f.commit, "--stored", f.stored, "--out", f.out}, more...), nil, &out, &errs)
	return code, out.String() + errs.String()
}

func (f fixture) result(t *testing.T) Result {
	t.Helper()
	data, err := os.ReadFile(filepath.Join(f.out, "result.json"))
	if err != nil {
		t.Fatal(err)
	}
	var r Result
	if err := json.Unmarshal(data, &r); err != nil {
		t.Fatal(err)
	}
	return r
}

func TestOnlyAPassIsAPass(t *testing.T) {
	t.Setenv(madeUp, "1")
	want := map[string]string{"TestMadeUpPass": Passed, "TestMadeUpFail": Failed, "TestMadeUpBlocked": Blocked, "TestMadeUpFailThenBlocked": Failed, "TestMadeUpBlockedSkip": Blocked, "TestMadeUpBlockedPart": Blocked, "TestMadeUpSaysBlocked": Failed,
		"TestMadeUpBlockedThenPanic": Failed, "TestMadeUpBlockedThenExit": Failed, "TestMadeUpBlockedPartThenExit": Failed, "TestMadeUpSilentFailBesideBlocked": Failed, "TestMadeUpLogThenSkip": Skipped, "TestMadeUpSkip": Skipped, "TestMadeUpSkippedPart": Skipped,
		"TestMadeUpCrash": Failed, "TestMadeUpQuietExit": Failed}
	for test, status := range want {
		t.Run(test, func(t *testing.T) {
			f := app(t, head+goEntry("J-001", test))
			code, text := f.run()
			r := f.result(t)
			if len(r.Journeys) != 1 || r.Journeys[0].Status != status {
				t.Fatalf("want %s, got %+v\n%s", status, r.Journeys, text)
			}
			if pass := status == Passed; (code == 0) != pass || (r.Verdict == Passed) != pass {
				t.Fatalf("exit %d, verdict %s for a journey that is %s", code, r.Verdict, status)
			}
			o := r.Journeys[0]
			if len(o.Tests) != 1 {
				t.Fatalf("%+v", o)
			}
			log, err := os.ReadFile(filepath.Join(f.out, o.Tests[0].Log))
			if err != nil || fmt.Sprintf("%x", sha256.Sum256(log)) != o.Tests[0].LogSHA256 || o.ProgramSHA256 == "" || r.Commit != f.commit {
				t.Fatalf("the result does not name its log, program and commit: %v %+v", err, r)
			}
		})
	}
}

func TestAJourneyIsAsGoodAsItsWorstTest(t *testing.T) {
	t.Setenv(madeUp, "1")
	for names, status := range map[string]string{
		`["TestMadeUpPass", "TestMadeUpFail", "TestMadeUpBlocked"]`: Failed,
		`["TestMadeUpBlocked", "TestMadeUpSkip", "TestMadeUpPass"]`: Blocked,
		`["TestMadeUpPass", "TestMadeUpSkip"]`:                      Skipped,
	} {
		f := app(t, head+strings.Replace(goEntry("J-001", "NAMES"), `"NAMES"`, names, 1))
		code, text := f.run()
		o := f.result(t).Journeys[0]
		if code != 1 || o.Status != status || len(o.Tests) != strings.Count(names, "Test") {
			t.Errorf("%s: exit %d, %+v, want %s\n%s", names, code, o, status, text)
		}
	}
}

func TestBatchReasonsStayWithTheirTests(t *testing.T) {
	t.Setenv(madeUp, "1")
	names := `["TestMadeUpSensitiveBlocked", "TestMadeUpSafeBlocked", "TestMadeUpSafeBlockedSkip", "TestMadeUpSkip"]`
	f := app(t, head+strings.Replace(goEntry("J-001", "NAMES"), `"NAMES"`, names, 1))
	if code, text := f.run(); code != 1 {
		t.Fatalf("exit %d: %s", code, text)
	}
	r := f.result(t)
	want := map[string]struct{ status, reason string }{
		"TestMadeUpSafeBlocked":      {Blocked, "the previous session has no verified baseline or cleanup"},
		"TestMadeUpSafeBlockedSkip":  {Blocked, "the engine's data root is not the disposable folder; nothing was written"},
		"TestMadeUpSensitiveBlocked": {Blocked, "a test prerequisite was unavailable"},
		"TestMadeUpSkip":             {Skipped, "a test or subtest skipped"},
	}
	for _, test := range r.Journeys[0].Tests {
		expected, ok := want[test.Test]
		if !ok || test.Status != expected.status || test.Reason != expected.reason {
			t.Errorf("unexpected outcome: %+v", test)
		}
		delete(want, test.Test)
	}
	if len(want) != 0 {
		t.Errorf("missing outcomes: %+v", want)
	}
	if o := r.Journeys[0]; o.Status != Blocked || o.Reason != "the previous session has no verified baseline or cleanup" {
		t.Errorf("journey lost its attributed blocked reason: %+v", o)
	}
	data, err := os.ReadFile(filepath.Join(f.out, "result.json"))
	if err != nil || bytes.Contains(data, []byte("password=secret")) {
		t.Fatalf("unsafe result or read failure: %v", err)
	}
}

func TestAJourneyWithoutAGoTestIsMissing(t *testing.T) {
	t.Setenv(madeUp, "1")
	f := app(t, head+goEntry("J-001", "TestMadeUpPass")+entry("J-002", "")+entry("J-003", "state = \"declared\""))
	if code, text := f.run(); code != 2 || !strings.Contains(text, "J-002") {
		t.Fatalf("unbound leaf should stop the entire selection before launch: %d %s", code, text)
	}
	if _, err := os.Stat(f.out); !os.IsNotExist(err) {
		t.Fatalf("a missing test started a partial run: %v", err)
	}
}

func TestAProgramThatDoesNotReportTheTestIsNoPass(t *testing.T) {
	for log, status := range map[string]string{
		"testing: warning: no tests to run\nPASS\n":            Missing,
		"--- PASS: TestX (0.00s)\n":                            Missing,
		"\x16--- PASS: TestXY (0.00s)\n":                       Missing,
		"\x16--- PASS: TestX (0.00s)\n":                        Passed,
		"text\x16--- PASS: TestX (0.00s)\n":                    Passed,
		"\x16--- PASS: TestX (0.0s)\n\x16--- PASS: TestX (0s)": Missing,
	} {
		if got, reason := judge([]byte(log), "TestX", nil); got != status {
			t.Errorf("%q: %s (%s), want %s", log, got, reason, status)
		}
	}
}

func TestRunRefusesBeforeAnythingStarts(t *testing.T) {
	two := head + goEntry("J-001", "TestMadeUpPass") + entry("J-002", "state = \"declared\"") + strings.Replace(entry("J-003", ""), `"macos", "windows", "linux"`, `"ios"`, 1)
	for name, c := range map[string]struct {
		args   []string
		change func(t *testing.T, f fixture)
		says   string
	}{
		"unknown id":       {args: []string{"--id", "J-009"}, says: "not in journeys.toml"},
		"id twice":         {args: []string{"--id", "J-001", "--id", "J-001"}, says: "twice"},
		"declared id":      {args: []string{"--id", "J-002"}, says: "only declared"},
		"another platform": {args: []string{"--id", "J-003"}, says: "not for"},
		"another commit":   {args: []string{"--commit", strings.Repeat("a", 40)}, says: "not " + strings.Repeat("a", 40)},
		"failed build": {says: "its build at", change: func(t *testing.T, f fixture) {
			record, err := os.ReadFile(f.stored)
			if err != nil {
				t.Fatal(err)
			}
			failed := bytes.Replace(record, []byte(`"qa-go":{"build_status":"pass"`), []byte(`"qa-go":{"build_status":"fail"`), 1)
			if bytes.Equal(failed, record) {
				t.Fatal("the record has no build status")
			}
			if err := os.WriteFile(f.stored, failed, 0o600); err != nil {
				t.Fatal(err)
			}
		}},
		"changed program": {says: "hashes to", change: func(t *testing.T, f fixture) {
			name := "made-up"
			if Platform() == "windows" {
				name += ".exe"
			}
			if err := os.WriteFile(filepath.Join(f.root, "bin", name), []byte("changed"), 0o700); err != nil {
				t.Fatal(err)
			}
		}},
	} {
		t.Run(name, func(t *testing.T) {
			f := app(t, two)
			if c.change != nil {
				c.change(t, f)
			}
			code, text := f.run(c.args...)
			if code != 2 || !strings.Contains(text, c.says) {
				t.Fatalf("exit %d: %s", code, text)
			}
			if _, err := os.Stat(f.out); !os.IsNotExist(err) {
				t.Fatalf("a refused run left %s (%v)", f.out, err)
			}
		})
	}
}

func TestAResultIsNeverOverwritten(t *testing.T) {
	f := app(t, head+goEntry("J-001", "TestMadeUpPass"))
	if err := os.Mkdir(f.out, 0o700); err != nil {
		t.Fatal(err)
	}
	if code, text := f.run(); code != 2 {
		t.Fatalf("exit %d: %s", code, text)
	}
}

func TestCheckRefusesABadManifest(t *testing.T) {
	good := goEntry("J-001", "TestMadeUpPass")
	for name, c := range map[string]struct{ text, says string }{
		"good":             {head + good, ""},
		"no binding":       {head + entry("J-002", ""), "J-002 has no Go test"},
		"group":            {head + good + entry("J-003", `members = ["J-001"]`), ""},
		"no journey":       {head, "no [[journey]]"},
		"version":          {strings.Replace(head, "1", "2", 1) + good, "version must be 1"},
		"same id":          {head + good + good, "listed twice"},
		"id with a folder": {head + goEntry("../J", "TestMadeUpPass"), "the id must be"},
		"unknown test":     {head + goEntry("J-001", "TestNotThere"), "no TestNotThere in qa"},
		"not a test name":  {head + goEntry("J-001", "Test.*"), "not the name of a test"},
		"no test":          {head + goEntry("J-001", "") + "\n", "not the name of a test"},
		"a missing second": {head + strings.Replace(good, `"TestMadeUpPass"`, `["TestMadeUpPass", "TestNotThere"]`, 1), "no TestNotThere in qa"},
		"a test twice":     {head + strings.Replace(good, `"TestMadeUpPass"`, `["TestMadeUpPass", "TestMadeUpPass"]`, 1), "named twice"},
		"an empty list":    {head + strings.Replace(good, `"TestMadeUpPass"`, `[]`, 1), "test is missing"},
		"unknown go key":   {head + strings.Replace(good, "dir =", "folder =", 1), `"folder" is unknown`},
		"dir outside":      {head + strings.Replace(good, `"qa"`, `"../qa"`, 1), "not inside the app"},
		"bad output":       {head + strings.Replace(good, "qa-go/made-up", "made-up", 1), "no '/'"},
		"unknown platform": {head + strings.Replace(good, "linux", "beos", 1), "unknown platform"},
		"unknown state":    {head + entry("J-001", `state = "later"`), "state must be"},
	} {
		t.Run(name, func(t *testing.T) {
			f := app(t, c.text)
			var out, errs bytes.Buffer
			code := Main([]string{"check", "--root", f.root}, nil, &out, &errs)
			if want := map[bool]int{true: 0, false: 2}[c.says == ""]; code != want || !strings.Contains(errs.String(), c.says) {
				t.Fatalf("exit %d: %s%s", code, out.String(), errs.String())
			}
		})
	}
}

func TestRefuseAmbiguousAndStaleRoutesBeforeLaunch(t *testing.T) {
	good := goEntry("J-001", "TestMadeUpPass")
	for key, text := range map[string]string{
		"stale selector":          good + "runner = \"scenario\"\n",
		"retired installed route": good + "surface = \"installed\"\n",
		"unmanaged desktop":       good + "surface = \"dev\"\n",
		"desktop without reset":   good + "surface = \"dev\"\nbatch = \"hidden\"\n",
		"desktop read only":       good + "surface = \"dev\"\nbatch = \"hidden\"\nreset = \"read-only\"\n",
		"unknown surface":         good + "surface = \"prod\"\n",
		"unknown token":           good + "tokens = [\"anything\"]\n",
		"unknown tier":            good + "tier = \"hidden\"\n",
		"repeated host":           strings.Replace(good, "\"linux\"", "\"windows\"", 1),
		"duplicate mapping":       good + goEntry("J-002", "TestMadeUpPass"),
		"empty group":             entry("J-release", "members = []"),
		"unknown member":          good + entry("J-release", "members = [\"J-099\"]"),
		"unbound selector":        good + entry("J-002", "surface = \"dev\""),
		"unsafe batch":            good + "batch = \"same\"\n",
	} {
		t.Run(key, func(t *testing.T) {
			f := app(t, head+text)
			if code, output := f.run(); code != 2 {
				t.Fatalf("expected early refusal, got %d %s", code, output)
			}
			if _, err := os.Stat(f.out); !os.IsNotExist(err) {
				t.Fatalf("touched output %s: %v", f.out, err)
			}
		})
	}
}

func TestMadeUpOther(t *testing.T) {
	if os.Getenv(madeUp) == "" {
		return
	}
	t.Log("the other journey")
}

func TestMadeUpDiagnostic(t *testing.T) {
	if os.Getenv(madeUp) == "" {
		return
	}
	fmt.Println("path and private customer words do not belong in evidence")
}

func TestCompatibleLeavesShareOneProgramAndNeverDoubleCountAGroup(t *testing.T) {
	t.Setenv(madeUp, "1")
	batch := "surface = \"engine\"\nbatch = \"read-only\"\nreset = \"read-only\"\n"
	classes := goEntry("J-001", "TestMadeUpPass") + batch + goEntry("J-002", "TestMadeUpOther") + batch
	for _, ids := range [][]string{nil, {"--id", "J-release"}, {"--id", "J-002", "--id", "J-001"}} {
		f := app(t, head+classes+entry("J-release", "members = [\"J-001\", \"J-002\"]"))
		if code, text := f.run(ids...); code != 0 {
			t.Fatalf("%v: %d %s", ids, code, text)
		}
		r := f.result(t)
		if len(r.Journeys) != 2 || r.Journeys[0].Tests[0].Log != r.Journeys[1].Tests[0].Log {
			t.Fatalf("want two leaves from one process, got %+v", r.Journeys)
		}
	}
}

func TestNoPrivateDiagnosticsInReceiptOrTestLog(t *testing.T) {
	t.Setenv(madeUp, "1")
	f := app(t, head+goEntry("J-001", "TestMadeUpDiagnostic"))
	if code, text := f.run(); code != 0 {
		t.Fatalf("%d %s", code, text)
	}
	for _, file := range []string{"result.json", f.result(t).Journeys[0].Tests[0].Log} {
		data, err := os.ReadFile(filepath.Join(f.out, file))
		if err != nil || bytes.Contains(data, []byte("private customer words")) {
			t.Fatalf("%s retained private output or could not be read: %v", file, err)
		}
	}
}

func TestRefusePartialBuildAndStaleOutput(t *testing.T) {
	for key, old := range map[string]string{"build_status": "pass", "tests_status": "pass", "to": "build"} {
		f := app(t, head+goEntry("J-001", "TestMadeUpPass"))
		record, err := os.ReadFile(f.stored)
		if err != nil {
			t.Fatal(err)
		}
		record = bytes.Replace(record, []byte(fmt.Sprintf("%q:%q", key, old)), []byte(fmt.Sprintf("%q:\"fail\"", key)), 1)
		if err := os.WriteFile(f.stored, record, 0o600); err != nil {
			t.Fatal(err)
		}
		if code, output := f.run(); code != 2 {
			t.Errorf("%s was accepted: %s", key, output)
		}
	}
}

func TestBatchRejectsPartialOrExtraTestEvents(t *testing.T) {
	const run = "\x16=== RUN   TestA\n"
	const done = "\x16--- PASS: TestA (0.00s)\n"
	const end = "\x16PASS\n"
	for _, log := range []string{run + done, done + end, run + run + done + end, run + done + done + end, run + done + run + done + end, run + done + "\x16=== RUN   TestZ\n" + end, run + "\x16=== RUN   TestA/sub\n" + done + end, run + done + end + end, run + done + end + "\x16=== RUN   TestZ", run + done + "\x16PASS", run + done + "\x16FAIL\n"} {
		if _, err := reconcile([]byte(log), []string{"TestA"}, nil); err == nil {
			t.Fatalf("accepted %q", log)
		}
	}
	if _, err := reconcile([]byte(run+done+end), []string{"TestA"}, nil); err != nil {
		t.Fatal(err)
	}
}

func TestSourceThatMovedAfterBuildIsRefused(t *testing.T) {
	f := app(t, head+goEntry("J-001", "TestMadeUpPass"))
	if err := os.WriteFile(filepath.Join(f.root, "journeys.toml"), []byte(head+goEntry("J-001", "TestMadeUpOther")), 0o600); err != nil {
		t.Fatal(err)
	}
	if code, text := f.run(); code != 2 || !strings.Contains(text, "checkout") {
		t.Fatalf("changed source ran: %d %s", code, text)
	}
	if _, err := os.Stat(f.out); !os.IsNotExist(err) {
		t.Fatal("a stale checkout created evidence")
	}
}

func TestAProgramWithoutAResetObservationCannotShareASession(t *testing.T) {
	t.Setenv(madeUp, "1")
	f := app(t, head+programs+goEntry("J-001", "TestMadeUpPass")+"surface = \"dev\"\nbatch = \"hidden\"\nreset = \"verified\"\n")
	if code, text := f.run(); code == 0 {
		t.Fatalf("program without any session observations qualified: %d %s", code, text)
	}
}

// A failed close or a wrong program disqualifies the run, and each test keeps the outcome it reported.
func TestAFailedSessionKeepsWhatEachTestReported(t *testing.T) {
	t.Setenv(madeUp, "1")
	session := func(id, test string) string {
		return goEntry(id, test) + "surface = \"dev\"\nbatch = \"hidden\"\nreset = \"verified\"\n"
	}
	text := head + programs + session("J-001", "TestMadeUpSessionPass") + session("J-002", "TestMadeUpSessionFail")
	app0, helper := programSum("made-up-dev"), programSum("right-ctl")
	for name, c := range map[string]struct{ close, app, helper, reason string }{
		"close not verified": {"failed", app0, helper, "the restore of the owner's data is not verified"},
		"no such state":      {"restored", app0, helper, "no matching session or baseline observation"},
		"another app":        {"separate", programSum("other"), helper, "the session did not run the app and right-ctl that Gate stored"},
		"another right-ctl":  {"separate", app0, programSum("other"), "the session did not run the app and right-ctl that Gate stored"},
		"separate":           {"separate", app0, helper, ""},
	} {
		t.Run(name, func(t *testing.T) {
			t.Setenv(madeUpTests, "TestMadeUpSessionPass,TestMadeUpSessionFail")
			t.Setenv(madeUpClose, c.close)
			t.Setenv(madeUpApp, c.app)
			t.Setenv(madeUpHelper, c.helper)
			f := app(t, text)
			code, out := f.run()
			r := f.result(t)
			if code != 1 || r.Verdict != Failed || len(r.Programs) != 1 || r.Programs[0].Status != Failed || r.Programs[0].Reason != c.reason {
				t.Fatalf("exit %d %+v\n%s", code, r, out)
			}
			if r.Journeys[0].Status != Passed || r.Journeys[1].Status != Failed || r.Journeys[1].Reason != "a test or its cleanup failed" {
				t.Fatalf("the outcomes were replaced: %+v", r.Journeys)
			}
		})
	}
	t.Run("only passing tests", func(t *testing.T) {
		t.Setenv(madeUpTests, "TestMadeUpSessionPass")
		t.Setenv(madeUpApp, app0)
		t.Setenv(madeUpHelper, helper)
		for closed, verdict := range map[string]string{"separate": Passed, "failed": Failed} {
			t.Setenv(madeUpClose, closed)
			f := app(t, head+programs+session("J-001", "TestMadeUpSessionPass"))
			code, out := f.run()
			if r := f.result(t); (code == 0) != (verdict == Passed) || r.Verdict != verdict || r.Journeys[0].Status != Passed {
				t.Fatalf("close %s: exit %d %+v\n%s", closed, code, r, out)
			}
		}
	})
	t.Run("no programs named", func(t *testing.T) {
		f := app(t, head+session("J-001", "TestMadeUpSessionPass"))
		if code, out := f.run(); code != 2 || !strings.Contains(out, "[programs]") {
			t.Fatalf("a desktop journey ran without its programs: %d %s", code, out)
		}
	})
}

func TestASignedCopyOfGatesAppQualifiesAndASwappedOneDoesNot(t *testing.T) {
	gate := digests{app: "app", code: "code", controller: "tool", controllerCode: "tool code"}
	for name, c := range map[string]struct {
		under digests
		s     observation.Session
		want  bool
	}{
		"the stored file":        {gate, observation.Session{AppSHA256: "app", HelperSHA256: "tool"}, true},
		"signed since":           {gate, observation.Session{AppSHA256: "signed", AppCodeSHA256: "code", HelperSHA256: "tool"}, true},
		"swapped":                {gate, observation.Session{AppSHA256: "other", AppCodeSHA256: "other", HelperSHA256: "tool"}, false},
		"a tool signed since":    {gate, observation.Session{AppSHA256: "app", HelperSHA256: "signed", HelperCodeSHA256: "tool code"}, true},
		"a swapped tool":         {gate, observation.Session{AppSHA256: "app", HelperSHA256: "other", HelperCodeSHA256: "other"}, false},
		"no tool code in Gate":   {digests{app: "app", controller: "tool"}, observation.Session{AppSHA256: "app", HelperSHA256: "other"}, false},
		"another tool":           {gate, observation.Session{AppSHA256: "app", AppCodeSHA256: "code", HelperSHA256: "other"}, false},
		"no code digest in Gate": {digests{app: "app", controller: "tool"}, observation.Session{AppSHA256: "other", HelperSHA256: "tool"}, false},
	} {
		if got := c.under.ran(&c.s); got != c.want {
			t.Errorf("%s: %v", name, got)
		}
	}
}

func TestAProgramThatFailsAfterItsTestsKeepsTheirOutcomes(t *testing.T) {
	log := []byte("\x16=== RUN   TestA\n\x16--- PASS: TestA (0.00s)\n\x16PASS\n")
	got, err := reconcile(log, []string{"TestA"}, errors.New("exit status 1"))
	if err == nil || got["TestA"].Status != Passed {
		t.Fatalf("%v %+v", err, got)
	}
}

func TestWorkerDeadlinesAndControllerDisconnect(t *testing.T) {
	const mark = "RK_JOURNEY_TEST_WAIT"
	if os.Getenv(mark) == "1" {
		if os.Getenv("RIGHTKIT_JOURNEY_SESSION_FILE") != "" {
			if _, err := io.Copy(io.Discard, os.Stdin); err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile("settled", []byte("closed"), 0o600); err != nil {
				t.Fatal(err)
			}
			return
		}
		time.Sleep(2 * time.Minute)
		return
	}
	t.Setenv(mark, "1")
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	for _, managed := range []bool{false, true} {
		dir := t.TempDir()
		file := ""
		if managed {
			file = filepath.Join(dir, "session.json")
		}
		cmd := exec.Command(exe, "-test.run=^TestWorkerDeadlinesAndControllerDisconnect$")
		cmd.Dir = dir
		cmd.SysProcAttr = proc.PlainSysProcAttr()
		start := time.Now()
		_, reason := runWorker(cmd, &transcript{}, 400*time.Millisecond, file, Journey{Surface: "dev", Reset: "verified"})
		if reason == "" || time.Since(start) > 12*time.Second {
			t.Fatalf("deadline not enforced: %s", reason)
		}
		if managed {
			if got, err := os.ReadFile(filepath.Join(dir, "settled")); err != nil || string(got) != "closed" {
				t.Fatalf("worker did not receive the disconnect: %v", err)
			}
		}
	}
}

func TestTranscriptDrainsExcessWithoutKeepingIt(t *testing.T) {
	var b transcript
	data := bytes.Repeat([]byte("test"), maxTranscript/4+2)
	if n, err := b.Write(data); n != len(data) || err != nil || !b.overflow || b.buf.Len() != maxTranscript {
		t.Fatalf("drain %d: %v", n, err)
	}
}

// A program that stops early takes the outcome of the test that ran, and no other.
func TestAProgramThatStopsEarlyKeepsWhatEndedBefore(t *testing.T) {
	const a = "\x16=== RUN   TestA\n\x16--- PASS: TestA (1.25s)\n"
	const b = "\x16=== RUN   TestB\n"
	selected := []string{"TestA", "TestB", "TestC"}
	for name, c := range map[string]struct{ log, why, b string }{
		"deadline":          {a + b, "program deadline expired", Failed},
		"cut in a line":     {a + b + "half a li", "test transcript exceeded the in-memory limit", Failed},
		"died":              {a + b, "", Failed},
		"stopped between":   {a, "program deadline expired", Missing},
		"skipped, then cut": {a + b + "\x16--- SKIP: TestB (0.00s)\n", "program deadline expired", Skipped},
	} {
		got, err := outcomes([]byte(c.log), selected, errors.New("exit status 1"), c.why)
		if err == nil || got["TestA"].Status != Passed || got["TestA"].DurationMS != 1250 || got["TestB"].Status != c.b || got["TestC"].Status != Missing {
			t.Errorf("%s: %v %+v", name, err, got)
		}
		if c.why != "" && !strings.HasSuffix(got["TestC"].Reason, c.why) {
			t.Errorf("%s: the reason is lost: %q", name, got["TestC"].Reason)
		}
	}
	if got, err := outcomes([]byte(a+a), selected, nil, "program deadline expired"); err == nil || got != nil {
		t.Errorf("a repeated test gave outcomes: %+v", got)
	}
}

func TestWhatIsWrittenAfterTheControllerIsGoneIsNoOutcome(t *testing.T) {
	var b transcript
	_, _ = b.Write([]byte("before\n"))
	b.freeze()
	if n, err := b.Write([]byte("after\n")); n != 6 || err != nil || b.buf.String() != "before\n" {
		t.Fatalf("%d %v %q", n, err, b.buf.String())
	}
}

func TestAReceiptNamesItsRunAndItsLoginSession(t *testing.T) {
	t.Setenv(madeUp, "1")
	t.Setenv("SSH_CONNECTION", "made up")
	f := app(t, head+goEntry("J-001", "TestMadeUpPass"))
	f.run()
	r := f.result(t)
	if len(r.RunID) < 20 || !r.Host.Remote || r.Host.OS == "" || r.Host.Session == "" {
		t.Fatalf("%q %+v", r.RunID, r.Host)
	}
	if runtime.GOOS != "linux" && (r.Host.OS == "unknown" || r.Host.Session == "unknown") {
		t.Fatalf("this system does say its version and session: %+v", r.Host)
	}
}

func TestMadeUpRealSkip(t *testing.T) {
	if realSuite == nil {
		t.Skip("made up")
	}
	realSuite.Session(t, "skip")
	t.Skip("a part this host has not")
}

func TestMadeUpRealAfter(t *testing.T) {
	if realSuite == nil {
		t.Skip("made up")
	}
	realSuite.Session(t, "after")
}
