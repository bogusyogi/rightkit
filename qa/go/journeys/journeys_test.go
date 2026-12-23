package journeys

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"crypto/sha256"
)

// The made-up journeys: this test program, started again by the runner, with the switch set. Without the switch they do nothing.
const madeUp = "QA_JOURNEYS_MADE_UP"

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

const testCommit = "0123456789abcdef0123456789abcdef01234567"

type fixture struct{ root, stored, out string }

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
	f.stored, f.out = filepath.Join(f.root, "stored.json"), filepath.Join(f.root, "out")
	// The gate names a Windows program with .exe.
	bin, name := filepath.Join(f.root, "bin"), "made-up"
	if Platform() == "windows" {
		name += ".exe"
	}
	record, err := json.Marshal(map[string]any{"commit": testCommit, "to": "build", "class_a": "pass", "build_status": "pass",
		"tests_status": "pass", "tree": testCommit, "workspaces": map[string]any{"qa-go": map[string]any{"build_status": "pass", "not_stored": []string{}, "stored": []any{map[string]any{
			"step": "build:1", "class": "build", "folder": bin, "sha256": map[string]string{name: fmt.Sprintf("%x", sha256.Sum256(program))}}}}}})
	if err != nil {
		t.Fatal(err)
	}
	for _, dir := range []string{bin, filepath.Join(f.root, "qa")} {
		if err := os.Mkdir(dir, 0o700); err != nil {
			t.Fatal(err)
		}
	}
	for file, data := range map[string][]byte{filepath.Join(bin, name): program, f.stored: record,
		filepath.Join(f.root, "qa", "made_up_test.go"): source, filepath.Join(f.root, "journeys.toml"): []byte(manifest)} {
		if err := os.WriteFile(file, data, 0o700); err != nil {
			t.Fatal(err)
		}
	}
	return f
}

const head = "version = 1\napp = \"made-up\"\n"

func entry(id, more string) string {
	return fmt.Sprintf("[[journey]]\nid = %q\ntitle = \"made up\"\nplatforms = [\"macos\", \"windows\", \"linux\"]\nrelease_critical = true\n%s\n", id, more)
}

func goEntry(id, test string) string {
	return entry(id, fmt.Sprintf("go = { output = \"qa-go/made-up\", dir = \"qa\", test = %q }", test))
}

func (f fixture) run(more ...string) (int, string) {
	var out, errs bytes.Buffer
	code := Main(append([]string{"run", "--root", f.root, "--commit", testCommit, "--stored", f.stored, "--out", f.out}, more...), nil, &out, &errs)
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
			if err != nil || fmt.Sprintf("%x", sha256.Sum256(log)) != o.Tests[0].LogSHA256 || o.ProgramSHA256 == "" || r.Commit != testCommit {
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

func TestAJourneyWithoutAGoTestIsMissing(t *testing.T) {
	t.Setenv(madeUp, "1")
	f := app(t, head+goEntry("J-001", "TestMadeUpPass")+entry("J-002", "")+entry("J-003", "state = \"declared\""))
	if code, text := f.run(); code != 1 {
		t.Fatalf("exit %d: %s", code, text)
	}
	r := f.result(t)
	if len(r.Journeys) != 2 || r.Journeys[0].Status != Passed || r.Journeys[1].Status != Missing || r.Verdict != Failed {
		t.Fatalf("%+v", r)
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
			failed := bytes.Replace(record, []byte(`{"qa-go":{"build_status":"pass"`), []byte(`{"qa-go":{"build_status":"fail"`), 1)
			if bytes.Equal(failed, record) {
				t.Fatal("the record has no build status")
			}
			if err := os.WriteFile(f.stored, failed, 0o600); err != nil {
				t.Fatal(err)
			}
		}},
		"changed program": {says: "hashes to", change: func(t *testing.T, f fixture) {
			files, err := filepath.Glob(filepath.Join(f.root, "bin", "*"))
			if err != nil || len(files) != 1 {
				t.Fatal(files, err)
			}
			if err := os.WriteFile(files[0], []byte("changed"), 0o700); err != nil {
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
