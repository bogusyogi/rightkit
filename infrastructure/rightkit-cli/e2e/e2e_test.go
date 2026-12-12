// Package e2e takes the minimal reference application through the real gate, with the real floor and real Cargo.
//
// It runs when RIGHTKIT_E2E_GATE and RIGHTKIT_E2E_STANDARD name a built `gate` and `gate-standard`:
//
//	RIGHTKIT_E2E_GATE=/path/gate RIGHTKIT_E2E_STANDARD=/path/gate-standard go test -count=1 -v ./e2e
//
// Without them it is skipped, and says so: nothing here stands in for the gate.
package e2e

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	"rightkit/internal/door"
	"rightkit/internal/release"
	"rightkit/internal/testutil"
)

type box struct {
	t        *testing.T
	root     string
	rightkit string
	env      []string
}

func (b *box) run(args ...string) (string, int) {
	cmd := exec.Command(b.rightkit, args...)
	cmd.Dir, cmd.Env = b.root, b.env
	out, err := cmd.CombinedOutput()
	code := 0
	if exit, ok := err.(*exec.ExitError); ok {
		code = exit.ExitCode()
	} else if err != nil {
		b.t.Fatal(err)
	}
	b.t.Logf("$ rightkit %s  (exit %d)\n%s", strings.Join(args, " "), code, out)
	return string(out), code
}

func (b *box) result(args ...string) (door.Result, int) {
	cmd := exec.Command(b.rightkit, append(args, "--one-shot", "--json")...)
	cmd.Dir, cmd.Env = b.root, b.env
	out, err := cmd.Output()
	code := 0
	if exit, ok := err.(*exec.ExitError); ok {
		code = exit.ExitCode()
	}
	var res door.Result
	if json.Unmarshal(out, &res) != nil {
		b.t.Fatalf("rightkit %v: %s", args, out)
	}
	return res, code
}

func counts(res door.Result) (ran, cached int) {
	c, _ := res.ClassA["counts"].(map[string]any)
	r, _ := c["ran"].(float64)
	k, _ := c["cached"].(float64)
	return int(r), int(k)
}

func copyTree(t *testing.T, from, to string) {
	_ = filepath.Walk(from, func(path string, info os.FileInfo, err error) error {
		rel, _ := filepath.Rel(from, path)
		if err != nil || info.IsDir() {
			return err
		}
		raw, _ := os.ReadFile(path)
		dst := strings.TrimSuffix(filepath.ToSlash(rel), ".fixture")
		testutil.Write(t, to, map[string]string{dst: string(raw)})
		return nil
	})
}

func TestTheMinimalApplicationThroughTheRealGate(t *testing.T) {
	gate, standard := os.Getenv("RIGHTKIT_E2E_GATE"), os.Getenv("RIGHTKIT_E2E_STANDARD")
	if gate == "" || standard == "" {
		t.Skip("RIGHTKIT_E2E_GATE and RIGHTKIT_E2E_STANDARD are not set: the real gate was not run")
	}
	bin := t.TempDir()
	ext := ""
	if runtime.GOOS == "windows" {
		ext = ".exe"
	}
	rightkit := filepath.Join(bin, "rightkit"+ext)
	build := exec.Command("go", "build", "-trimpath", "-ldflags", "-X main.version=1.0.0", "-o", rightkit, "../cmd/rightkit")
	if out, err := build.CombinedOutput(); err != nil {
		t.Fatalf("%v\n%s", err, out)
	}
	for name, src := range map[string]string{"gate" + ext: gate, "gate-standard" + ext: standard} {
		raw, err := os.ReadFile(src)
		if err != nil {
			t.Fatal(err)
		}
		_ = os.WriteFile(filepath.Join(bin, name), raw, 0o755)
	}
	root := t.TempDir()
	if real, err := filepath.EvalSymlinks(root); err == nil {
		root = real
	}
	copyTree(t, filepath.Join("..", "testdata", "apps", "minimal"), root)
	testutil.Git(t, root, "init", "-q", "-b", "main")
	testutil.Commit(t, root, "the minimal application")
	home, published := t.TempDir(), t.TempDir()
	b := &box{t: t, root: root, rightkit: rightkit}
	for _, kv := range os.Environ() {
		if !strings.HasPrefix(kv, "GATE_") && !strings.HasPrefix(kv, "PATH=") {
			b.env = append(b.env, kv)
		}
	}
	b.env = append(b.env, "PATH="+bin+string(os.PathListSeparator)+os.Getenv("PATH"), "GATE_HOME="+home, "RIGHTKIT_PUBLISH_ROOT="+published, "RIGHTKIT_ALLOW_ONESHOT=1")
	pin, code := b.run("floor-pin", filepath.Join(bin, "gate-standard"+ext))
	if code != 0 {
		t.Fatal("the floor could not be pinned")
	}
	_ = os.WriteFile(filepath.Join(home, "floor.json"), []byte(pin), 0o644)

	// 1. Cold: Class A runs every check, then one job compiles, builds and tests.
	res, code := b.result("compile")
	if ran, _ := counts(res); code != 0 || res.Local != "pass" || ran != 3 || len(res.Jobs) != 1 {
		t.Fatalf("the first build: %+v %d", res, code)
	}
	// 2. The same again: nothing runs at all.
	res, code = b.result("compile")
	if ran, cached := counts(res); code != 0 || ran != 0 || cached != 3 || len(res.Jobs) != 0 || len(res.Cached) != 1 {
		t.Fatalf("an identical repeat runs nothing: %+v %d", res, code)
	}
	// 3. A commit that changes only a document: the floor reads every commit, and nothing else runs.
	testutil.Write(t, root, map[string]string{"docs/NOTES.md": "# Notes\n\nChanged.\n"})
	testutil.Commit(t, root, "documents only")
	res, code = b.result("compile")
	if ran, cached := counts(res); code != 0 || ran != 1 || cached != 2 || len(res.Jobs) != 0 {
		t.Fatalf("a documents-only commit runs the standard check and nothing else: %+v %d", res, code)
	}
	// 4. One source file edited: the job runs again, and Cargo compiles what the edit reaches.
	testutil.Write(t, root, map[string]string{"crates/core/src/lib.rs": "//! The library every other crate of the app builds on.\n\n/// A greeting for `name`.\npub fn greeting(name: &str) -> String {\n    format!(\"hello, {name}\")\n}\n\n/// A farewell for `name`.\npub fn farewell(name: &str) -> String {\n    format!(\"goodbye, {name}\")\n}\n\n#[cfg(test)]\nmod tests {\n    use super::greeting;\n\n    #[test]\n    fn greets_by_name() {\n        assert_eq!(greeting(\"gate\"), \"hello, gate\");\n    }\n}\n"})
	testutil.Commit(t, root, "a source edit")
	res, code = b.result("compile")
	if code != 0 || res.Local != "pass" || len(res.Jobs) != 1 || len(res.Anomalies) != 0 {
		t.Fatalf("a source edit: %+v %d", res, code)
	}
	// 5. A check can find it, so a check finds it: unformatted source never reaches the compiler.
	good := testutil.Git(t, root, "rev-parse", "HEAD")
	testutil.Write(t, root, map[string]string{"crates/cli/src/main.rs": "fn main() {println!(\"{}\", minimal_core::greeting(\"x\"));}\n"})
	testutil.Commit(t, root, "unformatted")
	res, code = b.result("compile")
	if code != 1 || res.Local != "fail" || len(res.Jobs) != 0 {
		t.Fatalf("unformatted source fails Class A and queues nothing: %+v %d", res, code)
	}
	// 6. A generated file edited by hand is refused by the floor, before anything compiles.
	testutil.Git(t, root, "reset", "-q", "--hard", good)
	raw, _ := os.ReadFile(filepath.Join(root, "gate.json"))
	_ = os.WriteFile(filepath.Join(root, "gate.json"), []byte(strings.Replace(string(raw), `"one_pass": true,`, "", 1)), 0o644)
	testutil.Commit(t, root, "the lint switched off by hand")
	out, code := b.run("compile", "--one-shot")
	if code != 1 || !strings.Contains(out, "RK2 gate.json is not what rightkit.json") || !strings.Contains(out, "nothing was compiled") {
		t.Fatalf("drift is refused in Class A: %d\n%s", code, out)
	}
	testutil.Git(t, root, "reset", "-q", "--hard", good)
	// 7. A private repository has no third command.
	if out, code := b.run("ci", "--one-shot"); code != 2 || !strings.Contains(out, "private") {
		t.Fatalf("`rightkit ci` in a private repository: %d\n%s", code, out)
	}
	// 8. Release: packaged through the gate, verified against the gate's record, published, read back.
	out, code = b.run("release", "--one-shot")
	if code != 0 || !strings.Contains(out, "PUBLISHED 0.1.0") {
		t.Fatalf("release: %d\n%s", code, out)
	}
	where := filepath.Join(published, "minimal", "0.1.0", release.System())
	var record release.Record
	raw, _ = os.ReadFile(filepath.Join(where, "release.json"))
	if json.Unmarshal(raw, &record) != nil || record.Commit != good || len(record.Packages) != 1 {
		t.Fatalf("the release record: %s", raw)
	}
	file := record.Packages[0].Files[0]
	if sum, _, err := release.Sha256File(filepath.Join(where, file.Name)); err != nil || sum != file.Sha256 {
		t.Fatalf("the published program is the packaged program: %s %s %v", sum, file.Sha256, err)
	}
	if said, err := exec.Command(filepath.Join(where, file.Name), "gate").Output(); err != nil || strings.TrimSpace(string(said)) != "hello, gate" {
		t.Fatalf("and it runs: %q %v", said, err)
	}
	// 9. The same release again: the gate answers from its store (no job), the package is found and verified, and
	// nothing is uploaded.
	out, code = b.run("release", "--one-shot")
	if code != 0 || !strings.Contains(out, "ALREADY PUBLISHED") || !strings.Contains(out, "nothing to run") {
		t.Fatalf("the same release again: %d\n%s", code, out)
	}
	// 10. The gate's store changed after the fact. The gate itself sees it (a stored output that no longer has its
	// recorded sum is never served), runs the package step again, and what is published is the program again.
	stored, _ := filepath.Glob(filepath.Join(home, "artifacts", "*", "dist", file.Name))
	if len(stored) != 1 {
		t.Fatalf("the stored package: %v", stored)
	}
	_ = os.Chmod(stored[0], 0o755)
	_ = os.WriteFile(stored[0], []byte("not the program"), 0o755)
	_ = os.RemoveAll(where)
	out, code = b.run("release", "--one-shot")
	if sum, _, err := release.Sha256File(filepath.Join(where, file.Name)); code != 0 || err != nil || sum != file.Sha256 || !strings.Contains(out, "pass     package:1") {
		t.Fatalf("a changed store is made again, never published as it is: %d %s %v\n%s", code, sum, err, out)
	}
}
