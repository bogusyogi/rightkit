package release

import (
	"bytes"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	"rightkit/internal/generate"
	"rightkit/internal/policy"
	"rightkit/internal/spec"
	"rightkit/internal/testutil"
)

type M = map[string]any

const cargoToml = "[workspace]\nmembers = [\"crates/cli\"]\n\n[workspace.package]\nversion = \"1.2.3\"\n\n[profile.release]\nstrip = \"symbols\"\n"

func specText(visibility, publish string) string {
	artifacts := `{"linux": ["release/tool"], "macos": ["release/tool"], "windows": ["release/tool.exe"]}`
	return `{"schema": 1, "rightkit": "1.0.0", "app": "tool", "visibility": "` + visibility + `",
  "workspaces": [{"id": "main", "kind": "rust", "reads": ["Cargo.toml", "crates"], "package": {"artifacts": ` + artifacts + `}}],
  "release": {"version": {"cargo": "Cargo.toml"}, "publish": ` + publish + `}}`
}

const dirPublish = `{"kind": "dir", "root_env": "TEST_PUBLISH_ROOT"}`

func tool() string {
	if runtime.GOOS == "windows" {
		return "tool.exe"
	}
	return "tool"
}

// stored makes what the gate would have stored for a package step: the collected dist folder under
// artifacts/<key>, and the exact sha256 map rustright fbd696b0 returns in its reply.
func stored(t *testing.T, root string) (dir string, digests map[string]string) {
	t.Helper()
	target := t.TempDir()
	testutil.Write(t, target, map[string]string{"release/" + tool(): "the program's bytes\n"})
	t.Setenv("GATE_WORKSPACE", "main")
	t.Setenv("GATE_TARGET_DIR", target)
	t.Setenv("GATE_LANE", "build")
	here, _ := os.Getwd()
	defer os.Chdir(here)
	_ = os.Chdir(root)
	if err := Collect(&bytes.Buffer{}); err != nil {
		t.Fatalf("collect: %v", err)
	}
	dir = filepath.Join(t.TempDir(), "artifacts", "KEY1")
	digests = map[string]string{}
	entries, _ := os.ReadDir(filepath.Join(target, generate.DistFolder))
	for _, e := range entries {
		src := filepath.Join(target, generate.DistFolder, e.Name())
		if err := copyFile(src, filepath.Join(dir, generate.DistFolder, e.Name())); err != nil {
			t.Fatal(err)
		}
		sum, _, _ := Sha256File(src)
		digests[generate.DistFolder+"/"+e.Name()] = sum
	}
	return dir, digests
}

func gateAnswers(dir string, digests map[string]string) testutil.Answer {
	return testutil.Answer{Args: []string{"ci"}, Always: true, Stdout: testutil.JSON(M{"status": "queued", "final": "pass",
		"results": []any{M{"job": "J1", "status": "pass", "workspace": "main", "gate_commit": "abc",
			"steps": []any{M{"name": "package:1", "status": "pass", "key": "KEY1", "artifacts": dir, "sha256": digests}}}}})}
}

func setup(t *testing.T, visibility, publish string) (root, sha, dest string) {
	t.Helper()
	root, sha = testutil.Repo(t, map[string]string{"rightkit.json": specText(visibility, publish), "Cargo.toml": cargoToml})
	dest = t.TempDir()
	t.Setenv("TEST_PUBLISH_ROOT", dest)
	t.Setenv("GATE_HOME", t.TempDir())
	return root, sha, dest
}

func TestTheVersionComesFromTheFileTheApplicationNames(t *testing.T) {
	root := t.TempDir()
	testutil.Write(t, root, map[string]string{
		"Cargo.toml":                "[package]\nname = \"x\"\nversion = \"0.4.0\"\n[dependencies]\nserde = { version = \"1\" }\n",
		"ws/Cargo.toml":             cargoToml,
		"src-tauri/tauri.conf.json": `{"version": "2.0.1", "plugins": {"updater": {"pubkey": "k"}}}`,
	})
	for want, src := range map[string]spec.VersionSource{"0.4.0": {Cargo: "Cargo.toml"}, "1.2.3": {Cargo: "ws/Cargo.toml"}, "2.0.1": {File: "src-tauri/tauri.conf.json", Pointer: "/version"}} {
		if got, err := VersionAt(root, src, nil); err != nil || got != want {
			t.Errorf("%+v: %q %v, want %s", src, got, err, want)
		}
	}
	if _, err := VersionAt(root, spec.VersionSource{File: "src-tauri/tauri.conf.json", Pointer: "/plugins/none"}, nil); err == nil {
		t.Error("a pointer to nothing is an error, not an empty version")
	}
}

func TestCollectMakesTheDeclaredOutputAndFailsOnAMissingFile(t *testing.T) {
	root, _, _ := setup(t, "private", dirPublish)
	dir, _ := stored(t, root)
	var man Manifest
	raw, _ := os.ReadFile(filepath.Join(dir, generate.DistFolder, ManifestFile))
	if err := json.Unmarshal(raw, &man); err != nil || man.App != "tool" || man.Version != "1.2.3" || man.System != System() || len(man.Files) != 1 || man.Files[0].Name != tool() {
		t.Fatalf("%+v %v", man, err)
	}
	// Content only: the same sources packaged again give the same manifest, byte for byte.
	for _, volatile := range []string{"commit", "time", "date", "job", "host", "path"} {
		if strings.Contains(strings.ToLower(string(raw)), `"`+volatile) {
			t.Errorf("the manifest names something volatile (%s):\n%s", volatile, raw)
		}
	}
	again, _ := stored(t, root)
	if second, _ := os.ReadFile(filepath.Join(again, generate.DistFolder, ManifestFile)); !bytes.Equal(raw, second) {
		t.Error("packaging the same files twice gave two manifests")
	}
	// A pattern that matches nothing fails the step.
	empty := t.TempDir()
	t.Setenv("GATE_TARGET_DIR", empty)
	here, _ := os.Getwd()
	defer os.Chdir(here)
	_ = os.Chdir(root)
	if err := Collect(&bytes.Buffer{}); err == nil || !strings.Contains(err.Error(), "matches nothing") {
		t.Fatalf("an incomplete package is not a package: %v", err)
	}
	// Outside a gate job the step does nothing at all.
	t.Setenv("GATE_LANE", "")
	if err := Collect(&bytes.Buffer{}); err == nil || !strings.Contains(err.Error(), "step of a gate job") {
		t.Fatalf("by hand: %v", err)
	}
}

func TestSidecarsAreStagedWhereTheBundlerLooks(t *testing.T) {
	said, err := exec.Command("rustc", "-vV").Output()
	if err != nil {
		t.Skip("no rustc on this machine to name its target")
	}
	triple := string(hostLine.FindSubmatch(said)[1])
	root, _ := testutil.Repo(t, map[string]string{
		"rightkit.json": `{"schema": 1, "app": "a", "visibility": "private", "workspaces": [{"id": "app", "kind": "tauri", "reads": ["src-tauri"],
			"frontend": {"reads": ["src"]}, "sidecars": ["engine"], "package": {"artifacts": {"linux": ["x"], "macos": ["x"], "windows": ["x"]}}}]}`,
		"src-tauri/tauri.conf.json": `{"build": {"frontendDist": "../dist"}, "bundle": {"externalBin": ["binaries/engine"]}}`,
	})
	target := t.TempDir()
	testutil.Write(t, target, map[string]string{"release/" + exe("engine"): "engine\n"})
	t.Setenv("GATE_WORKSPACE", "app")
	t.Setenv("GATE_TARGET_DIR", target)
	t.Setenv("GATE_LANE", "build")
	here, _ := os.Getwd()
	defer os.Chdir(here)
	_ = os.Chdir(root)
	if err := StageSidecars(&bytes.Buffer{}); err != nil {
		t.Fatal(err)
	}
	if raw, err := os.ReadFile(filepath.Join(root, "src-tauri", "binaries", exe("engine-"+triple))); err != nil || string(raw) != "engine\n" {
		t.Fatalf("the sidecar is beside the configuration, named with the target: %v", err)
	}
	if out := testutil.Git(t, root, "status", "--porcelain", "--untracked-files=no"); out != "" {
		t.Fatalf("staging changed the commit's own files: %s", out)
	}
}

func run(t *testing.T, root string, publish bool, answers ...testutil.Answer) (Report, int, func() []string) {
	t.Helper()
	t.Setenv("RIGHTKIT_ALLOW_ONESHOT", "1")
	program, calls := testutil.Fake(t, answers...)
	rep, code := Run(Options{Root: root, Publish: publish, OneShot: true, Gate: program, GH: program, Out: &bytes.Buffer{}, Err: &bytes.Buffer{}}, policy.Default())
	return rep, code, calls
}

// The whole path for a private application: package through the gate, verify against the gate's record, upload,
// read back, record. Then the same again changes nothing, and another commit cannot take the version.
func TestAReleasePublishesExactlyWhatTheGateStored(t *testing.T) {
	root, sha, dest := setup(t, "private", dirPublish)
	dir, digests := stored(t, root)
	rep, code, _ := run(t, root, true, gateAnswers(dir, digests))
	if code != 0 || rep.Status != "published" || rep.Version != "1.2.3" {
		t.Fatalf("%+v %d", rep, code)
	}
	where := filepath.Join(dest, "tool", "1.2.3", System())
	want, _, _ := Sha256File(filepath.Join(dir, generate.DistFolder, tool()))
	if got, _, err := Sha256File(filepath.Join(where, tool())); err != nil || got != want {
		t.Fatalf("the published file is the stored file: %s %s %v", got, want, err)
	}
	var record Record
	raw, _ := os.ReadFile(filepath.Join(where, recordFile))
	if json.Unmarshal(raw, &record) != nil || record.Commit != sha || record.Version != "1.2.3" || record.Packages[0].Files[0].Sha256 != want || record.PublishedAt == "" {
		t.Fatalf("the record carries the provenance: %s", raw)
	}
	if rep, code, _ = run(t, root, true, gateAnswers(dir, digests)); code != 0 || rep.Status != "already-published" {
		t.Fatalf("the same release again: %+v %d", rep, code)
	}
	testutil.Write(t, root, map[string]string{"notes.md": "another commit, the same version\n"})
	testutil.Commit(t, root, "second")
	rep, code, calls := run(t, root, true, gateAnswers(dir, digests))
	if code == 0 || rep.Status != "refused" || !strings.Contains(rep.Reason, "already published") {
		t.Fatalf("a version is published once: %+v %d", rep, code)
	}
	if c := calls(); c[0] != "" {
		t.Fatalf("that is found before the gate is asked to build anything: %v", c)
	}
}

// Every way the stored package can differ from what was packaged is refused, and nothing reaches the destination.
func TestAStoreThatIsNotWhatWasPackagedIsNeverPublished(t *testing.T) {
	for name, tamper := range map[string]func(dir string, digests map[string]string){
		"a file changed, its size kept": func(dir string, _ map[string]string) {
			_ = os.WriteFile(filepath.Join(dir, generate.DistFolder, tool()), []byte("the program's bytez\n"), 0o644)
		},
		"a file added": func(dir string, _ map[string]string) {
			_ = os.WriteFile(filepath.Join(dir, generate.DistFolder, "extra.bin"), []byte("x"), 0o644)
		},
		"the manifest rewritten to match a changed file": func(dir string, _ map[string]string) {
			path := filepath.Join(dir, generate.DistFolder, tool())
			_ = os.WriteFile(path, []byte("other bytes\n"), 0o644)
			sum, size, _ := Sha256File(path)
			var man Manifest
			manPath := filepath.Join(dir, generate.DistFolder, ManifestFile)
			raw, _ := os.ReadFile(manPath)
			_ = json.Unmarshal(raw, &man)
			man.Files[0].Sha256, man.Files[0].Size = sum, size
			raw, _ = json.Marshal(man)
			_ = os.WriteFile(manPath, raw, 0o644)
		},
		"gate digest map omits the file": func(_ string, digests map[string]string) {
			delete(digests, generate.DistFolder+"/"+tool())
		},
		"gate digest map carries an unmanifested dist file": func(_ string, digests map[string]string) {
			digests[generate.DistFolder+"/extra.bin"] = "0000"
		},
		"gate records the file as a link, not content": func(_ string, digests map[string]string) {
			digests[generate.DistFolder+"/"+tool()] = "link to ../elsewhere/" + tool()
		},
		"gate digest map omits the manifest": func(_ string, digests map[string]string) {
			delete(digests, generate.DistFolder+"/"+ManifestFile)
		},
		"the ran package step carries no digests at all": func(_ string, digests map[string]string) {
			for k := range digests {
				delete(digests, k)
			}
		},
	} {
		root, _, dest := setup(t, "private", dirPublish)
		dir, digests := stored(t, root)
		tamper(dir, digests)
		rep, code, _ := run(t, root, true, gateAnswers(dir, digests))
		if code == 0 || rep.Status != "refused" || !(strings.Contains(rep.Reason, "Nothing was published") || strings.Contains(rep.Reason, "RR-1")) {
			t.Errorf("%s: %+v %d", name, rep, code)
		}
		if entries, _ := os.ReadDir(dest); len(entries) != 0 {
			t.Errorf("%s: something reached the destination: %v", name, entries)
		}
	}
}

func TestAGateThatDidNotPassPublishesNothing(t *testing.T) {
	root, _, dest := setup(t, "private", dirPublish)
	rep, code, _ := run(t, root, true, testutil.Answer{Args: []string{"ci"}, Exit: 1, Stdout: testutil.JSON(M{"status": "class-a-failed", "final": "fail"})})
	if entries, _ := os.ReadDir(dest); code == 0 || rep.Status != "refused" || len(entries) != 0 {
		t.Fatalf("%+v %d %v", rep, code, entries)
	}
}

func TestPackageVerifiesAndPublishesNothing(t *testing.T) {
	root, _, dest := setup(t, "private", dirPublish)
	dir, digests := stored(t, root)
	rep, code, _ := run(t, root, false, gateAnswers(dir, digests))
	if entries, _ := os.ReadDir(dest); code != 0 || rep.Status != "packaged" || len(rep.Packages) != 1 || len(entries) != 0 {
		t.Fatalf("%+v %d %v", rep, code, entries)
	}
}

// A workspace the gate answers from its store requires authoritative stored folder + SHA-256 digests (rustright fbd696b0 RR-1).
// Historical jobs/ guessing is strictly refused even if an earlier job record exists on disk.
func TestAPackageTheGateAnsweredFromItsStoreIsFoundAndVerified(t *testing.T) {
	root, sha, _ := setup(t, "private", dirPublish)
	dir, digests := stored(t, root)
	cached := testutil.Answer{Args: []string{"ci"}, Always: true, Stdout: testutil.JSON(M{"status": "pass", "final": "pass", "cached": []any{"main"}, "results": []any{}})}
	if rep, code, _ := run(t, root, false, cached); code == 0 || !strings.Contains(rep.Reason, "RR-1") {
		t.Fatalf("without authoritative stored entry the release is refused naming RR-1: %+v", rep)
	}
	// Even with an earlier job record on disk, historical jobs/ guessing is forbidden.
	job := filepath.Join(os.Getenv("GATE_HOME"), "jobs", "0001-aa")
	testutil.Write(t, job, map[string]string{"result.json": testutil.JSON(M{"repo": root, "commit": sha, "workspace": "main", "status": "pass",
		"steps": []any{M{"name": "package:1", "status": "pass", "key": "KEY1", "artifacts": dir, "sha256": digests}}})})
	if rep, code, _ := run(t, root, false, cached); code == 0 || !strings.Contains(rep.Reason, "RR-1") {
		t.Fatalf("historical jobs/ guessing must be refused: %+v %d", rep, code)
	}
	// A stored entry without sha256 digests is also refused.
	noDigests := testutil.Answer{Args: []string{"ci"}, Always: true, Stdout: testutil.JSON(M{"status": "pass", "final": "pass", "cached": []any{"main"}, "results": []any{},
		"stored": M{"main": []any{M{"step": "package:1", "class": "package", "folder": dir}}}})}
	if rep, code, _ := run(t, root, false, noDigests); code == 0 || !strings.Contains(rep.Reason, "RR-1") {
		t.Fatalf("stored entry without sha256 digests must be refused: %+v %d", rep, code)
	}
	// With rustright fbd696b0 RR-1, stored names the folder and sha256 digests and verification succeeds.
	_ = os.RemoveAll(job)
	named := testutil.Answer{Args: []string{"ci"}, Always: true, Stdout: testutil.JSON(M{"status": "pass", "final": "pass", "cached": []any{"main"}, "results": []any{},
		"stored": M{"main": []any{M{"step": "package:1", "class": "package", "folder": dir, "sha256": digests}}}})}
	if rep, code, _ := run(t, root, false, named); code != 0 || rep.Packages[0].LocatedBy != "the gate's answer to this request" {
		t.Fatalf("%+v %d", rep, code)
	}
}

// Dirty working-tree edits to rightkit.json never affect release: the exact commit's rightkit.json is read.
func TestReleaseReadsSpecFromCommitNotWorkingTree(t *testing.T) {
	root, _, _ := setup(t, "private", dirPublish)
	dir, digests := stored(t, root)
	// Corrupt working-tree rightkit.json without committing it.
	if err := os.WriteFile(filepath.Join(root, spec.File), []byte("{corrupt working tree"), 0o644); err != nil {
		t.Fatal(err)
	}
	rep, code, _ := run(t, root, true, gateAnswers(dir, digests))
	if code != 0 || rep.Status != "published" {
		t.Fatalf("release must read rightkit.json from the exact commit, not working tree: %+v %d", rep, code)
	}
}

func runs(list ...M) testutil.Answer {
	return testutil.Answer{Args: []string{"run", "list"}, Always: true, Stdout: testutil.JSON(list)}
}

// A public application is released only when its CI has finished and passed for that commit. A run that was
// started is not a pass; the answer is found before anything is built.
func TestAPublicReleaseNeedsCIToHavePassedNotToHaveStarted(t *testing.T) {
	root, sha, _ := setup(t, "public", dirPublish)
	testutil.Git(t, root, "remote", "add", "origin", "https://github.com/example/tool.git")
	dir, digests := stored(t, root)
	title := "Gate " + sha + " (request R1)"
	for name, c := range map[string]struct {
		runs testutil.Answer
		want string
	}{
		"never started":             {runs(), "CI has not run for this commit"},
		"started, not finished":     {runs(M{"displayTitle": title, "headSha": sha, "attempt": 1, "status": "in_progress", "conclusion": ""}), "A started run is not a result"},
		"queued":                    {runs(M{"displayTitle": title, "headSha": sha, "attempt": 1, "status": "queued", "conclusion": ""}), "A started run is not a result"},
		"failed":                    {runs(M{"displayTitle": title, "headSha": sha, "attempt": 1, "status": "completed", "conclusion": "failure"}), "did not pass"},
		"re-run outside gate":       {runs(M{"displayTitle": title, "headSha": sha, "attempt": 2, "status": "completed", "conclusion": "success"}), "re-run outside the gate"},
		"wrong headSha":             {runs(M{"displayTitle": title, "headSha": "0000000000000000000000000000000000000000", "attempt": 1, "status": "completed", "conclusion": "success"}), "CI has not run for this commit"},
		"passed for another commit": {runs(M{"displayTitle": "Gate 0000000000000000000000000000000000000000 (request R0)", "headSha": "0000000000000000000000000000000000000000", "attempt": 1, "status": "completed", "conclusion": "success"}), "CI has not run for this commit"},
		"loose substring title":     {runs(M{"displayTitle": "Other workflow mentioning " + sha, "headSha": sha, "attempt": 1, "status": "completed", "conclusion": "success"}), "CI has not run for this commit"},
		"GitHub could not be asked": {testutil.Answer{Args: []string{"run", "list"}, Exit: 1}, "could not be asked"},
	} {
		rep, code, calls := run(t, root, true, c.runs, gateAnswers(dir, digests))
		if code == 0 || rep.Status != "refused" || !strings.Contains(rep.Reason, c.want) {
			t.Errorf("%s: %+v %d", name, rep, code)
		}
		for _, call := range calls() {
			if strings.HasPrefix(call, "ci ") {
				t.Errorf("%s: the gate was asked to build before CI's answer was known", name)
			}
		}
	}
	rep, code, calls := run(t, root, true, runs(M{"displayTitle": title, "headSha": sha, "attempt": 1, "status": "completed", "conclusion": "success", "url": "https://github.com/example/tool/actions/runs/7"}), gateAnswers(dir, digests))
	if code != 0 || rep.Status != "published" {
		t.Fatalf("%+v %d", rep, code)
	}
	if c := calls(); !strings.Contains(c[0], "run list --repo example/tool --workflow gate.yml --event workflow_dispatch --branch main") {
		t.Fatalf("the question put to GitHub: %v", c)
	}
}

func TestTheFloorIsTheStandardThenTheGeneratedFiles(t *testing.T) {
	pol := policy.Default()
	s, _ := spec.Parse([]byte(specText("private", dirPublish)))
	files, _ := generate.Files(s, pol)
	committed := map[string]string{"rightkit.json": specText("private", dirPublish), "Cargo.toml": cargoToml}
	for name, content := range files {
		committed[name] = string(content)
	}
	root, _ := testutil.Repo(t, committed)
	met := testutil.Answer{Always: true, Stdout: "app standard: met\n"}
	broken := testutil.Answer{Always: true, Exit: 1, Stdout: "S1 workspace main: 'reads' must name what it reads\napp standard: 1 rule(s) broken\n"}
	floor := func(a testutil.Answer) (int, string) {
		program, _ := testutil.Fake(t, a)
		var out bytes.Buffer
		return Floor(root, program, pol, &out), out.String()
	}
	if code, out := floor(met); code != 0 || !strings.Contains(out, "app standard: met") || !strings.Contains(out, "generated files are what rightkit.json gives") {
		t.Fatalf("in sync and meeting the standard: %d\n%s", code, out)
	}
	if code, out := floor(broken); code != 1 || !strings.Contains(out, "S1 workspace main") {
		t.Fatalf("the standard's own finding fails the floor, in the standard's own words: %d\n%s", code, out)
	}
	gate := filepath.Join(root, generate.GateFile)
	raw, _ := os.ReadFile(gate)
	_ = os.WriteFile(gate, bytes.Replace(raw, []byte(`"one_pass": true,`), nil, 1), 0o644)
	if code, out := floor(met); code != 1 || !strings.Contains(out, "RK2 gate.json is not what rightkit.json") {
		t.Fatalf("a step list edited by hand: %d\n%s", code, out)
	}
	_ = os.WriteFile(gate, raw, 0o644)
	_ = os.WriteFile(filepath.Join(root, spec.File), []byte(`{"schema": 1`), 0o644)
	if code, out := floor(met); code != 1 || !strings.Contains(out, "RK1") {
		t.Fatalf("a rightkit.json that cannot be read: %d\n%s", code, out)
	}
	// A repository that is not a RightKit application is held to the standard, and to nothing of RightKit's.
	_ = os.Remove(filepath.Join(root, spec.File))
	if code, out := floor(met); code != 0 || !strings.Contains(out, "not a RightKit application") {
		t.Fatalf("no rightkit.json: %d\n%s", code, out)
	}
	if code, _ := floor(broken); code != 1 {
		t.Fatal("and is still failed by the standard")
	}
}

func TestATauriWorkspacesOwnFilesAgreeWithItsDeclaration(t *testing.T) {
	text := `{"schema": 1, "app": "a", "visibility": "private", "workspaces": [{"id": "app", "kind": "tauri", "reads": ["src-tauri"],
		"frontend": {"reads": ["src"]}, "sidecars": ["engine"], "package": {"artifacts": {"linux": ["x"]}}}]}`
	s, err := spec.Parse([]byte(text))
	if err != nil {
		t.Fatal(err)
	}
	for conf, want := range map[string]string{
		`{"build": {"frontendDist": "../dist"}, "bundle": {"externalBin": ["binaries/engine"]}}`:                                     "",
		`{"build": {"frontendDist": "../dist", "beforeBuildCommand": "pnpm build"}, "bundle": {"externalBin": ["binaries/engine"]}}`: "beforeBuildCommand",
		`{"build": {"frontendDist": "../build"}, "bundle": {"externalBin": ["binaries/engine"]}}`:                                    "setup makes dist",
		`{"build": {"frontendDist": "../dist"}, "bundle": {"externalBin": []}}`:                                                      "names the sidecar engine",
		`{"build": {"frontendDist": "../dist"}, "bundle": {"externalBin": ["binaries/engine", "binaries/helper"]}}`:                  "bundles helper",
	} {
		root := t.TempDir()
		testutil.Write(t, root, map[string]string{"src-tauri/tauri.conf.json": conf})
		got := strings.Join(consistency(root, s), "\n")
		if (want == "") != (got == "") || !strings.Contains(got, want) {
			t.Errorf("%s:\n  want %q\n  got  %q", conf, want, got)
		}
	}
}

func TestTheFloorPinIsWhatTheGateReads(t *testing.T) {
	dir := t.TempDir()
	testutil.Write(t, dir, map[string]string{"rightkit": "one", "gate-standard": "two"})
	raw, err := FloorPin(filepath.Join(dir, "rightkit"), filepath.Join(dir, "gate-standard"))
	var pin struct {
		Cmd    []string `json:"cmd"`
		Sha256 []string `json:"sha256"`
	}
	if err != nil || json.Unmarshal(raw, &pin) != nil || len(pin.Cmd) != 3 || pin.Cmd[2] != "floor" || len(pin.Sha256) != 2 {
		t.Fatalf("%s %v", raw, err)
	}
	for i, sum := range pin.Sha256 {
		if got, _, _ := Sha256File(pin.Cmd[i]); got != sum || !filepath.IsAbs(pin.Cmd[i]) || len(sum) != 64 {
			t.Errorf("each pinned program is an absolute path with its own SHA-256: %s %s", pin.Cmd[i], sum)
		}
	}
}
