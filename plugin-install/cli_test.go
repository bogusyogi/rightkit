package plugininstall

import (
	"bytes"
	"encoding/json"
	"path/filepath"
	"testing"
)

func TestTheCommandPrintsOneReportAndSaysTheResultInItsExitCode(t *testing.T) {
	f := newHostFixture(t, "claude")
	file := filepath.Join(t.TempDir(), "product.json")
	raw, _ := json.Marshal(testProduct())
	writeFixtureFile(t, file, string(raw))
	writeFixtureFile(t, filepath.Join(f.home, ".claude.json"), "{}")
	writeFixtureFile(t, filepath.Join(f.home, ".claude", "projects", "x"), "")
	second := filepath.Join(f.home, "ClaudeProfiles", "b", ".claude")
	writeFixtureFile(t, filepath.Join(second, "projects", "x"), "")
	writeFixtureFile(t, filepath.Join(filepath.Dir(second), ".claude.json"), "{}")
	run := func(args ...string) (int, Report) {
		t.Helper()
		var out, errOut bytes.Buffer
		code := RunCLI(args, &out, &errOut, func(p Product, home, current string) HostEnv {
			env := f.env
			env.Product, env.Home, env.Current = p, home, current
			return env
		})
		var report Report
		if out.Len() > 0 {
			if err := json.Unmarshal(out.Bytes(), &report); err != nil {
				t.Fatalf("%v: %s", err, out.String())
			}
		} else if errOut.Len() == 0 {
			t.Fatal("nothing was said")
		}
		return code, report
	}
	common := []string{"--product", file, "--current", f.current, "--home", f.home, "--client", "claude"}
	with := func(op string, more ...string) []string { return append(append([]string{op}, common...), more...) }

	if code, r := run(with("status", "--find-profiles")...); code != ExitOK || r.Version != "1.0.1" || r.Hosts[0].State != StateAbsent || len(r.Profiles) != 1 || r.Profiles[0].Dir != second {
		t.Fatalf("status %d %+v", code, r)
	}
	if code, r := run(with("install")...); code != ExitOK || r.Status != "planned" || len(f.runner.calls) != 0 {
		t.Fatalf("plan %d %+v", code, r)
	}
	if code, r := run(with("install", "--confirm")...); code != ExitOK || r.Status != "complete" || r.Hosts[0].State != StateCurrent {
		t.Fatalf("install %d %+v", code, r)
	}
	if code, r := run(with("install", "--confirm", "--profile", second)...); code != ExitFailed || r.Status != "complete" || r.Profiles[0].Status != "failed" {
		t.Fatalf("a profile that does not read back: %d %+v", code, r)
	}
	for _, args := range [][]string{{}, {"remove"}, {"install"}, with("install", "stray"), {"install", "--product", file + "x", "--current", f.current}} {
		if code, _ := run(args...); code != ExitUsage {
			t.Errorf("%v: exit %d", args, code)
		}
	}
}
