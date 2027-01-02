package journeys

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
	"github.com/bogusyogi/rightkit/qa/go/rightctl"
)

// The stored test program of these tests is this one. With realBin set it runs a real rightctl.Suite, and its copy under the
// name of right-ctl answers as right-ctl does.
const realBin, realRestore = "QA_JOURNEYS_REAL_BIN", "QA_JOURNEYS_REAL_RESTORE"

var realSuite *rightctl.Suite

func TestMain(m *testing.M) {
	bin := os.Getenv(realBin)
	switch {
	case bin != "" && slices.Contains(os.Args, "qa"):
		fmt.Printf(`{"open":true,"hidden":%v,"pid":41,"closed":true,"helpers_stopped":true,"helpers":3,"restore":{"mode":%q,"restore_required":false,"pending":false}}`+"\n",
			os.Getenv(observation.SurfaceEnv) != "native", os.Getenv(realRestore))
		os.Exit(0)
	case bin != "" && os.Getenv(observation.FileEnv) != "":
		scratch, err := os.MkdirTemp(bin, "suite")
		if err != nil {
			panic(err)
		}
		realSuite = rightctl.NewSuite(rightctl.Config{App: "made-up", SuiteRoot: scratch,
			Isolation: &rightctl.Isolation{OwnerRoots: []string{filepath.Join(filepath.Dir(bin), "owner")}, ScratchRoots: []string{scratch}},
			RightCtl:  realProgram(bin, "right-ctl"), AppExe: realProgram(bin, "made-up-dev"),
			EvidenceRoot: bin, Visible: os.Getenv(observation.SurfaceEnv) == "native"})
		os.Exit(realSuite.Run(m))
	}
	os.Exit(m.Run())
}

func realProgram(bin, name string) string {
	if Platform() == "windows" {
		name += ".exe"
	}
	return filepath.Join(bin, name)
}

// A real suite writes the record and the real runner reads it.
func TestTheRunnerReadsWhatARealSuiteWrites(t *testing.T) {
	real := func(t *testing.T, surface, restore string) fixture {
		t.Helper()
		policy := "surface = \"" + surface + "\"\nbatch = \"one\"\nreset = \"verified\"\n"
		if surface == "native" {
			policy += "tokens = [\"focus\"]\n"
		}
		f := app(t, head+programs+goEntry("J-001", "TestMadeUpRealSkip")+policy+goEntry("J-002", "TestMadeUpRealAfter")+policy)
		bin := filepath.Join(f.root, "bin")
		program, err := os.ReadFile(realProgram(bin, "made-up"))
		if err != nil {
			t.Fatal(err)
		}
		record, err := os.ReadFile(f.stored)
		if err != nil {
			t.Fatal(err)
		}
		for _, name := range []string{"made-up-dev", "right-ctl"} {
			if err := os.WriteFile(realProgram(bin, name), program, 0o700); err != nil {
				t.Fatal(err)
			}
			record = bytes.ReplaceAll(record, []byte(programSum(name)), []byte(digest(program)))
		}
		if err := os.WriteFile(f.stored, record, 0o600); err != nil {
			t.Fatal(err)
		}
		t.Setenv(realBin, bin)
		t.Setenv(realRestore, restore)
		return f
	}
	for _, surface := range []string{"dev", "native"} {
		t.Run(surface, func(t *testing.T) {
			f := real(t, surface, "isolated")
			code, out := f.run("--id", "J-001", "--id", "J-002")
			r := f.result(t)
			if len(r.Programs) != 1 || r.Programs[0].Session == nil {
				t.Fatalf("exit %d, no session: %+v\n%s", code, r.Programs, out)
			}
			a, s := r.Programs[0], r.Programs[0].Session
			if code != 1 || a.SessionState != "recorded" || a.Reason != "" || s.Close != "closed" || s.Restore != "separate" || s.Reopen != "not-required" || s.AppPID != 41 || s.HelpersEnded != 3 {
				t.Fatalf("exit %d %+v %+v\n%s", code, a, s, out)
			}
			for _, other := range a.Unproven {
				if strings.HasPrefix(other, "made-up") || strings.HasPrefix(other, "right-ctl") {
					t.Fatalf("%s is Gate's", other)
				}
			}
			if r.Journeys[0].Status != Skipped || r.Journeys[1].Status != Blocked || r.Journeys[0].AppBuild != "matched" {
				t.Fatalf("%+v", r.Journeys)
			}
			if !strings.Contains(out, "restore separate, reopen not-required") || !strings.Contains(out, "login session") {
				t.Fatalf("the verdict hides what was not checked:\n%s", out)
			}
			data, err := json.Marshal(r)
			if err != nil || bytes.Contains(data, []byte(filepath.Base(filepath.Dir(f.root)))) {
				t.Fatalf("the receipt names a folder of this computer: %v", err)
			}
		})
	}
	t.Run("not restored", func(t *testing.T) {
		f := real(t, "dev", "unknown")
		f.run()
		a := f.result(t).Programs[0]
		if a.Session == nil || a.Session.Restore != "failed" || a.Status != Failed || !strings.Contains(a.Reason, "restore") {
			t.Fatalf("%+v", a)
		}
	})
	t.Run("another program beside the app", func(t *testing.T) {
		f := real(t, "dev", "isolated")
		bin := filepath.Join(f.root, "bin")
		record, err := os.ReadFile(f.stored)
		if err != nil {
			t.Fatal(err)
		}
		engine := filepath.Base(realProgram(bin, "engine"))
		record = bytes.Replace(record, []byte(`"sha256":{`), []byte(`"sha256":{"`+engine+`":"`+digest([]byte("Gate's engine"))+`",`), 1)
		for file, data := range map[string][]byte{f.stored: record, filepath.Join(bin, engine): []byte("MZ another engine")} {
			if err := os.WriteFile(file, data, 0o700); err != nil {
				t.Fatal(err)
			}
		}
		stranger := filepath.Base(realProgram(bin, "stranger"))
		if err := os.WriteFile(filepath.Join(bin, stranger), []byte("MZ unknown"), 0o700); err != nil {
			t.Fatal(err)
		}
		_, out := f.run()
		r := f.result(t)
		if u := r.Programs[0].Unproven; len(u) != 1 || u[0] != stranger || !strings.Contains(out, "not compared with Gate: "+stranger) {
			t.Errorf("unproven %v\n%s", u, out)
		}
		if a := r.Programs[0]; a.Session == nil || r.Journeys[0].AppBuild != "different" || a.Status != Failed {
			t.Fatalf("an engine that is not Gate's qualified: %+v\n%s", a, out)
		}
	})
}

func TestAPassWithoutAProvenAppSaysSo(t *testing.T) {
	t.Setenv(madeUp, "1")
	f := app(t, head+goEntry("J-001", "TestMadeUpPass")+"surface = \"native\"\ntokens = [\"focus\"]\n")
	code, out := f.run("--id", "J-001")
	if r := f.result(t); code != 0 || r.Journeys[0].AppBuild != "not-checked" || !strings.Contains(out, "passed   J-001  app build not checked") {
		t.Fatalf("exit %d %+v\n%s", code, r.Journeys, out)
	}
}

func TestOnlyTheCallersTerminalGetsTheOutput(t *testing.T) {
	t.Setenv(madeUp, "1")
	for show, args := range map[bool][]string{false: nil, true: {"--show-output"}} {
		f := app(t, head+goEntry("J-001", "TestMadeUpFail"))
		_, out := f.run(args...)
		if strings.Contains(out, "--- output of") != show {
			t.Errorf("--show-output %v:\n%s", show, out)
		}
		data, err := os.ReadFile(filepath.Join(f.out, "result.json"))
		if err != nil || bytes.Contains(data, []byte("--- output of")) {
			t.Errorf("the receipt holds the output: %v", err)
		}
	}
}
