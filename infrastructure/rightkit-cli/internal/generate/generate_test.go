package generate

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"testing"

	"rightkit/internal/policy"
	"rightkit/internal/spec"
)

// The reference applications of this pack. Each folder holds a rightkit.json and, committed beside it, exactly
// what RightKit generates from it.
var apps = []string{"minimal", "tauri-multi", "configs/rust-library", "configs/go-service", "configs/web-frontend", "configs/mobile"}

func appDir(t *testing.T, name string) string {
	t.Helper()
	dir := filepath.Join("..", "..", "testdata", "apps", filepath.FromSlash(name))
	if _, err := os.Stat(filepath.Join(dir, spec.File)); err != nil {
		t.Fatalf("the reference application %s is not under testdata/apps/: %v", name, err)
	}
	return dir
}

func load(t *testing.T, name string) *spec.Spec {
	t.Helper()
	s, err := spec.Load(appDir(t, name))
	if err != nil {
		t.Fatal(err)
	}
	return s
}

// gateList reads a generated gate.json the way the gate does: a step is a command or a table.
type gateList struct {
	Checks []struct {
		ID       string
		Standard bool
		Cmd      string
		Reads    []string
	}
	Setup      []json.RawMessage
	Workspaces []struct {
		ID                              string
		Reads                           []string
		OnePass                         bool `json:"one_pass"`
		Setup, B, Build, Package, Tests []json.RawMessage
	}
	CI *struct{ Workflow, Ref string }
}

type gateStep struct {
	Cmd     string
	Reads   []string
	Outputs []string
	Systems []string
	Signs   []policy.Pin
}

func stepOf(raw json.RawMessage) (s gateStep) {
	if json.Unmarshal(raw, &s.Cmd) != nil {
		_ = json.Unmarshal(raw, &s)
	}
	return s
}

func generated(t *testing.T, s *spec.Spec, pol policy.Policy) (gateList, map[string][]byte) {
	t.Helper()
	files, err := Files(s, pol)
	if err != nil {
		t.Fatal(err)
	}
	var list gateList
	if err := json.Unmarshal(files[GateFile], &list); err != nil {
		t.Fatalf("gate.json is not JSON: %v", err)
	}
	return list, files
}

// What is committed in every reference application is what this RightKit writes for it, byte for byte: the
// references in this pack cannot fall behind the generator, and a change to the generator shows as their diff.
func TestTheReferenceApplicationsAreInSync(t *testing.T) {
	for _, name := range apps {
		drift, err := Check(appDir(t, name), load(t, name), policy.Default())
		if err != nil || len(drift) > 0 {
			t.Errorf("%s: %v %v", name, err, drift)
		}
	}
}

func TestTheSameInputGivesTheSameBytes(t *testing.T) {
	for _, name := range apps {
		_, a := generated(t, load(t, name), policy.Default())
		_, b := generated(t, load(t, name), policy.Default())
		for file := range a {
			if !bytes.Equal(a[file], b[file]) {
				t.Errorf("%s: %s differs between two runs", name, file)
			}
		}
	}
}

// What every generated step list has, whatever the application: the properties the gate and its standard need.
func TestEveryGeneratedStepListHoldsToTheGatesShape(t *testing.T) {
	volatile := regexp.MustCompile(`(?i)\b[0-9a-f]{40}\b|20[0-9]{2}-[0-9]{2}-[0-9]{2}|sccache|RUSTC_WRAPPER|--all-features|target[/\\]release`)
	for _, name := range apps {
		s := load(t, name)
		list, files := generated(t, s, policy.Default())
		if len(list.Checks) == 0 || !list.Checks[0].Standard || list.Checks[0].Cmd != "" || len(list.Checks[0].Reads) != 0 {
			t.Errorf("%s: the first check is the machine's standard check, named and nothing more", name)
		}
		for _, c := range list.Checks[1:] {
			if strings.HasPrefix(c.ID, "lock-") && (!strings.HasPrefix(c.Cmd, "cargo metadata --locked --offline --format-version 1") || strings.Contains(c.Cmd, "--no-deps")) {
				t.Errorf("%s: %s must resolve the locked graph, got %s", name, c.ID, c.Cmd)
			}
			if c.Standard || c.Cmd == "" || len(c.Reads) == 0 {
				t.Errorf("%s: check %s needs a command and reads", name, c.ID)
			}
		}
		if volatile.Match(files[GateFile]) {
			t.Errorf("%s: gate.json holds a commit, a date, a compiler wrapper, --all-features or Cargo's own folder: %s", name, volatile.Find(files[GateFile]))
		}
		for _, ws := range list.Workspaces {
			all := [][]json.RawMessage{ws.Setup, ws.B, ws.Build, ws.Package, ws.Tests}
			if len(ws.B) == 0 || ws.Tests == nil {
				t.Errorf("%s/%s: a workspace has a 'b' step and names its 'tests'", name, ws.ID)
			}
			for _, r := range ws.Reads {
				if strings.Trim(r, "./") == "" {
					t.Errorf("%s/%s reads the whole repository", name, ws.ID)
				}
			}
			for _, raw := range ws.Setup {
				if st := stepOf(raw); len(st.Reads) == 0 || len(st.Outputs) == 0 {
					t.Errorf("%s/%s: setup step %q declares its reads and its outputs", name, ws.ID, st.Cmd)
				}
			}
			for _, stage := range all {
				for _, raw := range stage {
					cmd := stepOf(raw).Cmd
					if regexp.MustCompile(`\bcargo\s+(build|test|clippy)\b`).MatchString(cmd) && !(strings.Contains(cmd, "--release") && strings.Contains(cmd, "--locked")) {
						t.Errorf("%s/%s: %q is not --release --locked", name, ws.ID, cmd)
					}
				}
			}
			if kind := s.Workspace(ws.ID).Kind; kind == "rust" || kind == "tauri" {
				lint, noRun := ws.OnePass, false
				for _, raw := range ws.B {
					lint = lint || strings.Contains(stepOf(raw).Cmd, "cargo clippy")
					noRun = noRun || strings.Contains(stepOf(raw).Cmd, "--no-run")
				}
				if !lint || !noRun {
					t.Errorf("%s/%s: 'b' lints (or the workspace is one pass) and compiles the tests without running them", name, ws.ID)
				}
			}
		}
	}
}

func TestOnlyAPublicRepositoryIsGivenCI(t *testing.T) {
	pol := policy.Default()
	for _, name := range apps {
		s := load(t, name)
		list, files := generated(t, s, pol)
		workflow, has := files[".github/workflows/"+pol.CI.Workflow]
		if public := s.Visibility == "public"; has != public || (list.CI != nil) != public {
			t.Errorf("%s (%s): workflow %v, 'ci' in gate.json %v", name, s.Visibility, has, list.CI != nil)
		}
		if !has {
			continue
		}
		text := string(workflow)
		// Started by the gate's third command and by nothing else, with the three inputs the gate sends.
		on := text[strings.Index(text, "\non:\n")+5 : strings.Index(text, "\nrun-name:")]
		var triggers []string
		for _, line := range strings.Split(on, "\n") {
			if strings.HasPrefix(line, "  ") && !strings.HasPrefix(line, "   ") {
				triggers = append(triggers, strings.TrimSpace(line))
			}
		}
		if len(triggers) != 1 || triggers[0] != "workflow_dispatch:" {
			t.Errorf("%s: the workflow is started by %v", name, triggers)
		}
		for _, input := range []string{"      expected_sha:", "      expected_tree:", "      request_id:"} {
			if !strings.Contains(on, input) {
				t.Errorf("%s: the workflow does not take %s", name, strings.TrimSpace(input))
			}
		}
		for _, banned := range []string{"push:", "pull_request", "schedule:", "sccache", "RUSTC_WRAPPER", "cargo build", "cargo test", "@main", "@master"} {
			if strings.Contains(text, banned) {
				t.Errorf("%s: the workflow contains %q", name, banned)
			}
		}
		// One gate run does everything, after the tree has been checked via env (no direct inputs.* interpolation in run:); every action is pinned by its commit.
		tree, run := strings.Index(text, "EXPECTED_TREE: ${{ inputs.expected_tree }}"), strings.Index(text, "rightkit compile --one-shot")
		if tree < 0 || run < tree || strings.Count(text, "rightkit compile") != 1 {
			t.Errorf("%s: the workflow checks the tree via env, then makes one gate run", name)
		}
		if !strings.Contains(text, "timeout-minutes: 60\n") {
			t.Errorf("%s: G16 requires timeout-minutes: 60", name)
		}
		for _, uses := range regexp.MustCompile(`(?m)^\s+- uses: (\S+)`).FindAllStringSubmatch(text, -1) {
			if !regexp.MustCompile(`@[0-9a-f]{40}$`).MatchString(uses[1]) {
				t.Errorf("%s: %s is not pinned by a commit", name, uses[1])
			}
		}
		_, _, systems, _ := CIFor(s, pol)
		for _, system := range systems {
			if !strings.Contains(text, "{system: "+system+", os: "+pol.CI.Runners[system]+"}") {
				t.Errorf("%s: no job for %s", name, system)
			}
		}
		if !strings.Contains(text, "gate-home-${{ matrix.system }}-") {
			t.Errorf("%s: the shipped policy pins actions/cache, so the workflow caches GATE_HOME", name)
		}
	}
}

func TestACacheActionIsUsedOnlyWhenThePolicyPinsOne(t *testing.T) {
	pol := policy.Default()
	pol.Actions.Cache = ""
	_, files := generated(t, load(t, "tauri-multi"), pol)
	if text := string(files[".github/workflows/"+pol.CI.Workflow]); strings.Contains(text, "gate-home-") {
		t.Fatalf("without a pinned cache action no cache step is emitted:\n%s", text)
	}
	pol.Actions.Cache = "actions/cache@0000000000000000000000000000000000000000 # a test's pin"
	_, files = generated(t, load(t, "tauri-multi"), pol)
	text := string(files[".github/workflows/"+pol.CI.Workflow])
	for _, path := range []string{"cache", "artifacts", "builds", "cargo-build", "state/local-identities.json"} {
		if !strings.Contains(text, "${{ runner.temp }}/gate-home/"+path+"\n") {
			t.Errorf("the hosted cache omits %s", path)
		}
	}
	prefix := "gate-home-${{ matrix.system }}-" + pol.Gate.Commit + "-${{ hashFiles('gate.json', '**/rust-toolchain.toml', '**/Cargo.lock') }}-"
	if !strings.Contains(text, "key: "+prefix+"${{ inputs.expected_sha }}\n          restore-keys: |\n            "+prefix+"\n      - uses:") {
		t.Errorf("the gate home must restore only the same system, gate and inputs:\n%s", text)
	}
}

// A Tauri workspace with a sidecar: every compile and the test run are given the same cleared configuration,
// once for each kind of shell; the package stage stages the sidecar, bundles, and collects.
func TestATauriWorkspaceWithASidecar(t *testing.T) {
	list, _ := generated(t, load(t, "tauri-multi"), policy.Default())
	app := list.Workspaces[0]
	for stage, steps := range map[string][]json.RawMessage{"b": app.B, "build": app.Build, "tests": app.Tests} {
		systems := []string{}
		for _, raw := range steps {
			st := stepOf(raw)
			if !strings.Contains(st.Cmd, `TAURI_CONFIG`) || !strings.Contains(st.Cmd, `{"bundle":{"externalBin":[]}}`) || !strings.Contains(st.Cmd, "--features rightapp/custom-protocol") {
				t.Errorf("%s: %q is not given the cleared configuration and the workspace's features", stage, st.Cmd)
			}
			systems = append(systems, st.Systems...)
		}
		sort.Strings(systems)
		if strings.Join(systems, ",") != "linux,macos,windows" {
			t.Errorf("%s: one variant for each system exactly once, got %v", stage, systems)
		}
	}
	var cmds []string
	for _, raw := range app.Package {
		st := stepOf(raw)
		cmds = append(cmds, st.Cmd)
		if !contains(st.Reads, "rightkit.json") || !contains(st.Reads, "src-tauri/tauri.conf.json") {
			t.Errorf("package step %q reads rightkit.json and the version's file, which decide what it makes: %v", st.Cmd, st.Reads)
		}
	}
	if strings.Join(cmds, " | ") != "rightkit step stage-sidecars | pnpm exec tauri build | rightkit step collect" {
		t.Errorf("the package stage: %v", cmds)
	}
	if last := stepOf(app.Package[len(app.Package)-1]); len(last.Outputs) != 1 || last.Outputs[0] != DistFolder {
		t.Errorf("the collected package is the one declared output: %v", last.Outputs)
	}
	if setup := stepOf(app.Setup[1]); setup.Cmd != "pnpm exec vite build" || setup.Outputs[0] != "dist" {
		t.Errorf("the frontend is a setup step's output: %+v", setup)
	}
}

func contains(list []string, want string) bool {
	for _, v := range list {
		if v == want {
			return true
		}
	}
	return false
}

func TestAWorkspaceThatLintsInAStepOfItsOwn(t *testing.T) {
	s := load(t, "minimal")
	off := false
	s.Workspaces[0].OnePass = &off
	list, _ := generated(t, s, policy.Default())
	ws := list.Workspaces[0]
	if ws.OnePass || stepOf(ws.B[0]).Cmd != "cargo clippy --workspace --locked --release --all-targets -- -D warnings" || len(ws.B) != 2 {
		t.Fatalf("with one pass off, 'b' is the lint and then the test compile: %s", ws.B)
	}
}

// Signing is a sealed step: the program and its digest come from RightKit's policy, never from the application,
// and without a pinned signer nothing is generated at all.
func TestASignedPackageNamesThePolicysSealedSigner(t *testing.T) {
	s := load(t, "tauri-multi")
	s.Workspaces[0].Package.Sign = true
	if _, err := Files(s, policy.Default()); err == nil || !strings.Contains(err.Error(), "pins no sealed signer") {
		t.Fatalf("the shipped policy pins no signer, so a signed package is refused: %v", err)
	}
	pol := policy.Default()
	sum := strings.Repeat("ab", 32)
	pol.Signer = map[string]policy.Pin{"windows": {Program: `C:\Program Files\RustRight\rightkit-sign.exe`, Sha256: sum}, "macos": {Program: "/usr/local/libexec/rustright/rightkit-sign", Sha256: sum}}
	list, _ := generated(t, s, pol)
	var signed []gateStep
	for _, raw := range list.Workspaces[0].Package {
		if st := stepOf(raw); len(st.Signs) > 0 {
			signed = append(signed, st)
		}
	}
	if len(signed) != 2 || signed[0].Cmd != "/usr/local/libexec/rustright/rightkit-sign" || signed[0].Systems[0] != "macos" ||
		signed[1].Cmd != `"C:\Program Files\RustRight\rightkit-sign.exe"` || signed[1].Signs[0].Sha256 != sum {
		t.Fatalf("one sealed step for each system, the pinned program as its only word: %+v", signed)
	}
	cmds := list.Workspaces[0].Package
	if stepOf(cmds[len(cmds)-1]).Cmd != "rightkit step collect" || len(stepOf(cmds[len(cmds)-2]).Signs) == 0 {
		t.Fatalf("the files are signed before they are collected, so what the gate stores is what was signed")
	}
}

// Check is the drift detector the floor runs.
func TestDriftIsNamedFileByFile(t *testing.T) {
	pol := policy.Default()
	s := load(t, "configs/rust-library")
	root := t.TempDir()
	if changed, err := Write(root, s, pol); err != nil || len(changed) != 3 {
		t.Fatalf("three files are written for a public Rust repository: %v %v", changed, err)
	}
	if drift, _ := Check(root, s, pol); len(drift) != 0 {
		t.Fatalf("what was just written is in sync: %v", drift)
	}
	if changed, _ := Write(root, s, pol); len(changed) != 0 {
		t.Fatalf("writing again changes nothing: %v", changed)
	}
	gate := filepath.Join(root, GateFile)
	raw, _ := os.ReadFile(gate)
	_ = os.WriteFile(gate, bytes.ReplaceAll(raw, []byte("\n"), []byte("\r\n")), 0o644)
	if drift, _ := Check(root, s, pol); len(drift) != 0 {
		t.Fatalf("a Windows checkout's line endings are not drift: %v", drift)
	}
	_ = os.WriteFile(gate, bytes.Replace(raw, []byte("--locked "), []byte(""), 1), 0o644)
	_ = os.Remove(filepath.Join(root, ToolchainFile))
	workflow := filepath.Join(root, ".github", "workflows", pol.CI.Workflow)
	text, _ := os.ReadFile(workflow)
	_ = os.WriteFile(workflow, bytes.Replace(text, []byte("  workflow_dispatch:"), []byte("  push:\n  workflow_dispatch:"), 1), 0o644)
	drift, _ := Check(root, s, pol)
	if len(drift) != 3 || !strings.Contains(strings.Join(drift, "\n"), "rust-toolchain.toml is missing") {
		t.Fatalf("an edited step list, a missing toolchain file and a workflow given a push trigger are each named: %v", drift)
	}
	// A repository that is private keeps no CI workflow, and one with no Rust keeps no toolchain file.
	private := load(t, "configs/go-service")
	_, _ = Write(root, s, pol)
	_, _ = Write(root, private, pol)
	drift, _ = Check(root, private, pol)
	if len(drift) != 2 {
		t.Fatalf("a leftover workflow and toolchain file are named: %v", drift)
	}
}
