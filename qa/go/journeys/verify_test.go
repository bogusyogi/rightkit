package journeys

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
)

func (f fixture) verify() (int, string, string) {
	var out, errs bytes.Buffer
	code := Main([]string{"verify", filepath.Join(f.out, "result.json"), "--root", f.root, "--stored", f.stored}, nil, &out, &errs)
	return code, out.String(), errs.String()
}

// verifiable runs a desktop journey and one without a session, both to a real pass.
func verifiable(t *testing.T) fixture {
	t.Helper()
	t.Setenv(madeUp, "1")
	t.Setenv(madeUpTests, "TestMadeUpSessionPass")
	t.Setenv(madeUpClose, "verified")
	t.Setenv(madeUpApp, programSum("made-up-dev"))
	t.Setenv(madeUpHelper, programSum("right-ctl"))
	f := app(t, head+programs+goEntry("J-001", "TestMadeUpSessionPass")+"surface = \"dev\"\nbatch = \"hidden\"\nreset = \"verified\"\n"+
		goEntry("J-002", "TestMadeUpPass"))
	if code, out := f.run(); code != 0 {
		t.Fatalf("exit %d\n%s", code, out)
	}
	return f
}

func (f fixture) write(t *testing.T, r Result) {
	t.Helper()
	data, err := json.Marshal(r)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(f.out, "result.json"), data, 0o600); err != nil {
		t.Fatal(err)
	}
}

func TestVerifyAcceptsOnlyTheFinishedPassOfWhatGateStored(t *testing.T) {
	f := verifiable(t)
	code, out, errs := f.verify()
	var v Verified
	if err := json.Unmarshal([]byte(out), &v); err != nil || code != 0 {
		t.Fatalf("exit %d: %v\n%s%s", code, err, out, errs)
	}
	good := f.result(t)
	if v.Commit != f.commit || v.Tree != good.Tree || v.ManifestSHA256 != good.ManifestSHA256 || v.RunID != good.RunID ||
		!slices.Equal(v.Passed, []string{"J-001", "J-002"}) || !slices.Equal(v.NotChecked, []string{"J-002"}) {
		t.Fatalf("%+v", v)
	}
	other := strings.Repeat("a", 64)
	for name, change := range map[string]func(r *Result){
		"schema 2":                func(r *Result) { r.Schema = "rightkit.journeys.go/2" },
		"unfinished":              func(r *Result) { r.Verdict = pending },
		"no end":                  func(r *Result) { r.EndedAt = r.StartedAt.Add(-1) },
		"another app":             func(r *Result) { r.App = "other" },
		"another platform":        func(r *Result) { r.Platform = "beos" },
		"another commit":          func(r *Result) { r.Commit = other[:40] },
		"another tree":            func(r *Result) { r.Tree = other[:40] },
		"another build":           func(r *Result) { r.BuildDigest = other },
		"another manifest":        func(r *Result) { r.ManifestSHA256 = other },
		"no journeys":             func(r *Result) { r.Journeys = nil },
		"an unknown journey":      func(r *Result) { r.Journeys[1].ID = "J-009" },
		"the same journey twice":  func(r *Result) { r.Journeys[1] = r.Journeys[0] },
		"a journey left out":      func(r *Result) { r.Journeys = r.Journeys[:1] },
		"a failed journey":        func(r *Result) { r.Journeys[1].Status = Failed },
		"a failed test":           func(r *Result) { r.Journeys[1].Tests[0].Status = Failed },
		"another test":            func(r *Result) { r.Journeys[1].Tests[0].Test = "TestMadeUpOther" },
		"no tests":                func(r *Result) { r.Journeys[1].Tests = nil },
		"another summary":         func(r *Result) { r.Journeys[1].Tests[0].LogSHA256 = other },
		"a claim about the app":   func(r *Result) { r.Journeys[1].AppBuild = "matched" },
		"another program":         func(r *Result) { r.Programs[1].SHA256 = other },
		"a failed program":        func(r *Result) { r.Programs[1].Status = Failed },
		"a program with a reason": func(r *Result) { r.Programs[0].Reason = "it did not close" },
		"a program left out":      func(r *Result) { r.Programs = r.Programs[:1] },
		"no session":              func(r *Result) { r.Programs[0].Session = nil },
		"an unknown session":      func(r *Result) { r.Programs[0].SessionState = "unknown" },
		"a session of no journey": func(r *Result) { r.Programs[1].Session = r.Programs[0].Session },
		"another app ran":         func(r *Result) { r.Programs[0].Session.AppSHA256 = other },
		"another right-ctl ran":   func(r *Result) { r.Programs[0].Session.HelperSHA256 = other },
		"no baseline":             func(r *Result) { r.Programs[0].Session.Baselines = nil },
		"not restored":            func(r *Result) { r.Programs[0].Session.Restore = observation.Unsuccessful },
		"not closed":              func(r *Result) { r.Programs[0].Session.Close = observation.Unsuccessful },
		"another reset":           func(r *Result) { r.Programs[0].Session.Reset = "restart" },
		"a hidden stranger": func(r *Result) {
			r.Programs[0].Session.Beside = map[string]observation.Program{"stranger": {SHA256: other}}
		},
	} {
		t.Run(name, func(t *testing.T) {
			r := f.result(t)
			change(&r)
			f.write(t, r)
			if code, out, errs := f.verify(); code != 1 || out != "" || !strings.Contains(errs, "no verified pass") {
				t.Errorf("exit %d\n%s%s", code, out, errs)
			}
			f.write(t, good)
		})
	}
	if code, _, errs := f.verify(); code != 0 {
		t.Fatalf("the untouched result no longer verifies: %s", errs)
	}
}

func TestVerifyReadsTheFilesAndNotOnlyTheResult(t *testing.T) {
	for name, change := range map[string]func(t *testing.T, f fixture) string{
		"summary changed": func(t *testing.T, f fixture) string {
			return filepath.Join(f.out, f.result(t).Journeys[1].Tests[0].Log)
		},
		"program changed": func(t *testing.T, f fixture) string { return realProgram(filepath.Join(f.root, "bin"), "made-up") },
		"app changed":     func(t *testing.T, f fixture) string { return realProgram(filepath.Join(f.root, "bin"), "made-up-dev") },
		"checkout moved":  func(t *testing.T, f fixture) string { return filepath.Join(f.root, "new.txt") },
		"unknown field":   func(t *testing.T, f fixture) string { return "" },
	} {
		t.Run(name, func(t *testing.T) {
			f := verifiable(t)
			if file := change(t, f); file != "" {
				if err := os.WriteFile(file, []byte("changed"), 0o700); err != nil {
					t.Fatal(err)
				}
			} else {
				file := filepath.Join(f.out, "result.json")
				data, err := os.ReadFile(file)
				if err != nil {
					t.Fatal(err)
				}
				if err := os.WriteFile(file, bytes.Replace(data, []byte("{"), []byte(`{"installed":true,`), 1), 0o600); err != nil {
					t.Fatal(err)
				}
			}
			if code, out, errs := f.verify(); code != 1 || out != "" {
				t.Errorf("exit %d\n%s%s", code, out, errs)
			}
		})
	}
}

func TestVerifyRefusesAFailedRunAndAWrongCall(t *testing.T) {
	t.Setenv(madeUp, "1")
	f := app(t, head+goEntry("J-001", "TestMadeUpFail"))
	f.run()
	if code, out, _ := f.verify(); code != 1 || out != "" {
		t.Fatalf("a failed run verified: %d %s", code, out)
	}
	for _, args := range [][]string{{"verify"}, {"verify", "--stored", f.stored}, {"verify", "result.json", "--root", f.root}} {
		var out, errs bytes.Buffer
		if code := Main(args, nil, &out, &errs); code != 2 {
			t.Errorf("%v: exit %d %s", args, code, errs.String())
		}
	}
}
