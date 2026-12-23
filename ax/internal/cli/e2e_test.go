package cli

// End-to-end tests (OD-24). Every test runs right-ax's own command line
// against real child processes: the test binary re-executed as an MCP
// server, a command-line program, an agent adapter, a verifier or a judge
// (internal/fixture), and as right-ax itself.

import (
	"bytes"
	"encoding/json"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/ax/internal/fixture"
	"github.com/bogusyogi/rightkit/ax/internal/version"
)

const selfMarker = "right-ax-self"

func TestMain(m *testing.M) {
	fixture.Dispatch()
	if len(os.Args) > 1 && os.Args[1] == selfMarker {
		os.Exit(Run(os.Args[2:], os.Stdout, os.Stderr))
	}
	os.Exit(m.Run())
}

type project struct {
	repo     string
	artifact string
	program  string // the fixture binary inside the artifact, as a manifest token
	absolute string // the same binary, as an absolute path
}

func newProject(t *testing.T) *project {
	t.Helper()
	name := "fixture"
	if runtime.GOOS == "windows" {
		name += ".exe"
	}
	p := &project{repo: t.TempDir(), artifact: t.TempDir(), program: "${ARTIFACT_ROOT}/" + name}
	p.absolute = fixture.Install(t, p.artifact, name)
	return p
}

func (p *project) write(t *testing.T, relative string, value any) {
	t.Helper()
	target := filepath.Join(p.repo, filepath.FromSlash(relative))
	if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
		t.Fatal(err)
	}
	data, isBytes := value.([]byte)
	if !isBytes {
		var err error
		if data, err = json.MarshalIndent(value, "", "  "); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(target, data, 0o644); err != nil {
		t.Fatal(err)
	}
}

type object = map[string]any

func (p *project) manifest(t *testing.T, surfaces, ax object) {
	t.Helper()
	if ax["scenariosDir"] == nil {
		ax["scenariosDir"] = "ax/scenarios"
	}
	if ax["gates"] == nil {
		ax["gates"] = object{"conformance": "hard"}
	}
	p.write(t, ".rightax.json", object{"schemaVersion": 3, "surfaces": surfaces, "ax": ax})
}

func (p *project) mcp(kind string, extra object) object {
	surface := object{"command": p.program, "args": []string{fixture.Marker, "mcp-" + kind}, "cwd": "${ARTIFACT_ROOT}"}
	for key, value := range extra {
		surface[key] = value
	}
	return object{"mcp": surface}
}

func (p *project) cli(kind string, extra object) object {
	surface := object{"command": p.program, "args": []string{fixture.Marker, "cli-" + kind}}
	for key, value := range extra {
		surface[key] = value
	}
	return object{"cli": surface}
}

func run(t *testing.T, args ...string) (int, string, string) {
	t.Helper()
	var stdout, stderr bytes.Buffer
	code := Run(args, &stdout, &stderr)
	return code, stdout.String(), stderr.String()
}

func runJSON(t *testing.T, args ...string) (int, object) {
	t.Helper()
	code, stdout, stderr := run(t, args...)
	var out object
	if err := json.Unmarshal([]byte(stdout), &out); err != nil {
		t.Fatalf("right-ax %s: exit %d, stdout is not JSON (%v)\nstdout: %s\nstderr: %s", strings.Join(args, " "), code, err, stdout, stderr)
	}
	return code, out
}

// at walks nested objects and arrays: at(v, "mcp", "rows", 0, "tool").
func at(value any, path ...any) any {
	for _, step := range path {
		switch key := step.(type) {
		case string:
			node, _ := value.(object)
			value = node[key]
		case int:
			list, _ := value.([]any)
			if key >= len(list) {
				return nil
			}
			value = list[key]
		}
	}
	return value
}

func dump(value any) string {
	data, _ := json.MarshalIndent(value, "", "  ")
	return string(data)
}

func wantExit(t *testing.T, got, want int, report any) {
	t.Helper()
	if got != want {
		t.Fatalf("exit code %d, want %d\n%s", got, want, dump(report))
	}
}

func row(report object, tool string) object {
	rows, _ := at(report, "mcp", "rows").([]any)
	for _, item := range rows {
		if entry, _ := item.(object); entry["tool"] == tool {
			return entry
		}
	}
	return nil
}

func check(report object, id string) object {
	checks, _ := at(report, "cli", "checks").([]any)
	for _, item := range checks {
		if entry, _ := item.(object); entry["id"] == id {
			return entry
		}
	}
	return nil
}

// ---- command line ----

func TestUsage(t *testing.T) {
	if code, stdout, _ := run(t, "--version"); code != 0 || strings.TrimSpace(stdout) != "right-ax "+version.Version {
		t.Fatalf("--version: exit %d, %q", code, stdout)
	}
	if code, stdout, _ := run(t, "--help"); code != 0 || !strings.Contains(stdout, "ax conformance") {
		t.Fatalf("--help: exit %d", code)
	}
	if code, stdout, _ := run(t, "ax", "conformance", "--help"); code != 0 || !strings.Contains(stdout, "--profile") {
		t.Fatalf("ax conformance --help: exit %d, %q", code, stdout)
	}
	for _, args := range [][]string{
		{"nonsense"}, {"ax"}, {"ax", "conformance", "--nope"}, {"ax", "static", "a", "b"}, {"plugin", "init"},
		{"ax", "report", "--format"}, {"marketplace", "build", "stray"}, {"adopt", ".", "--serve-arg", "x"},
	} {
		if code, _, stderr := run(t, args...); code != 2 || !strings.Contains(stderr, "right-ax") {
			t.Errorf("right-ax %s: exit %d, want 2 (stderr %q)", strings.Join(args, " "), code, stderr)
		}
	}
}

func TestOldManifestIsRefusedByName(t *testing.T) {
	p := newProject(t)
	p.write(t, ".rightax.json", object{"schemaVersion": 2, "surfaces": object{}, "ax": object{"scenariosDir": "ax/scenarios", "gates": object{}}})
	code, _, stderr := run(t, "ax", "static", p.repo)
	if code != 2 || !strings.Contains(stderr, "schemaVersion") {
		t.Fatalf("exit %d, stderr %q", code, stderr)
	}
}

// ---- MCP conformance ----

func TestMCPToolsWithoutReadOnlyHintAreNotCalled(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.mcp("good", nil), object{})
	code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact, "--profile", "mcp")
	wantExit(t, code, 3, report)
	if at(report, "verdict") != "unproven" || at(report, "mcp", "initialize", "era") != "modern" {
		t.Fatalf("verdict or era wrong\n%s", dump(report))
	}
	// Three tools sit on two pages: the count proves nextCursor was followed.
	if at(report, "mcp", "toolCount") != float64(3) || at(report, "mcp", "probedCount") != float64(2) {
		t.Fatalf("toolCount/probedCount wrong\n%s", dump(report))
	}
	if entry := row(report, "write_note"); entry == nil || entry["status"] != "uninspected" || entry["probed"] != false {
		t.Fatalf("write_note should be an uninspected row\n%s", dump(report))
	}
	if entry := row(report, "echo_text"); entry == nil || entry["status"] != "pass" {
		t.Fatalf("echo_text should pass\n%s", dump(report))
	}
	if _, err := os.Stat(filepath.Join(p.artifact, "write_note_was_called")); err == nil {
		t.Fatal("write_note was called although it does not declare readOnlyHint")
	}
}

func TestMCPProbeToolsOptsIn(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.mcp("good", object{"probeTools": []string{"write_note"}}), object{})
	code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact, "--profile", "mcp")
	// The fixture's write_note leaves a file in the artifact, so the opted-in
	// probe is visible twice: the file exists, and the artifact changed.
	wantExit(t, code, 1, report)
	if at(report, "fatal", "code") != "artifact_mutated" {
		t.Fatalf("want artifact_mutated\n%s", dump(report))
	}
	if _, err := os.Stat(filepath.Join(p.artifact, "write_note_was_called")); err != nil {
		t.Fatal("probeTools named write_note and it was not called")
	}
}

func TestMCPEveryToolProbedPasses(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.mcp("pure", nil), object{})
	code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact)
	wantExit(t, code, 0, report)
	if at(report, "mcp", "probedCount") != float64(2) || at(report, "verdict") != "pass" {
		t.Fatalf("want two probed tools and a pass\n%s", dump(report))
	}
}

func TestMCPLegacyServer(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.mcp("legacy", nil), object{})
	code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact)
	wantExit(t, code, 3, report)
	if at(report, "mcp", "initialize", "era") != "legacy" || at(report, "mcp", "toolCount") != float64(3) {
		t.Fatalf("want a legacy server with three tools\n%s", dump(report))
	}
}

func TestMCPFailuresAndUnproven(t *testing.T) {
	for _, item := range []struct {
		kind string
		exit int
	}{
		{"empty", 3},          // nothing to probe is not a pass
		{"list-error", 1},     // tools/list failed
		{"loop", 1},           // a repeated cursor is an unread list
		{"missing-fields", 1}, // a 2026-07-28 list result without its required fields
		{"old-modern", 1},     // a modern server that does not speak 2026-07-28
		{"exit", 1},           // the server never answers
		{"nonconforming", 1},
	} {
		t.Run(item.kind, func(t *testing.T) {
			p := newProject(t)
			p.manifest(t, p.mcp(item.kind, nil), object{})
			code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact)
			wantExit(t, code, item.exit, report)
			if item.kind == "exit" && at(report, "mcp", "fatal", "code") != "server_unreachable" {
				t.Fatalf("want a server_unreachable finding\n%s", dump(report))
			}
		})
	}
}

func TestMCPNonconformingRows(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.mcp("nonconforming", nil), object{})
	_, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact)
	for _, tool := range []string{"accepts_anything", "throws", "bare_error", "thin_error"} {
		if entry := row(report, tool); entry == nil || entry["status"] != "fail" {
			t.Errorf("%s should fail\n%s", tool, dump(entry))
		}
	}
	if at(row(report, "thin_error"), "checks", "typedErrorContract", "status") != "fail" {
		t.Errorf("a typed error without retryable and remediation should fail the contract check\n%s", dump(row(report, "thin_error")))
	}
}

func TestMissingListFieldsAreNamed(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.mcp("missing-fields", nil), object{})
	_, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact)
	issues := dump(at(report, "mcp", "protocolIssues"))
	for _, field := range []string{"resultType", "ttlMs", "cacheScope"} {
		if !strings.Contains(issues, field) {
			t.Errorf("protocolIssues does not name %s: %s", field, issues)
		}
	}
}

// A legacy server that ignores server/discover is started again, so initialize
// is the first thing it sees. TestMCPLegacyServer answers discover with an error,
// which never exercises the relaunch.
func TestMCPSilentLegacyServerIsRelaunched(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.mcp("silent-legacy", nil), object{})
	code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact)
	wantExit(t, code, 3, report)
	if at(report, "mcp", "initialize", "era") != "legacy" || at(report, "mcp", "toolCount") != float64(3) {
		t.Fatalf("want a relaunched legacy server with three tools\n%s", dump(report))
	}
}

// The server floods 2000 notifications before every tools/list page. The run
// must still read both pages and finish; the flood is bounded, not fatal.
func TestMCPFloodingServerIsBounded(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.mcp("flood", nil), object{})
	code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact)
	wantExit(t, code, 3, report)
	if at(report, "mcp", "toolCount") != float64(3) || at(report, "mcp", "probedCount") != float64(2) {
		t.Fatalf("want both pages read through the flood\n%s", dump(report))
	}
}

// A server that is alive but answers nothing is abandoned: the discover probe
// times out after 10s, the server is started again, and the initialize request
// times out after the 60s request timeout. The finding is server_unreachable.
func TestMCPSilentServerFailsInBoundedTime(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.mcp("hang", nil), object{})
	code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact)
	wantExit(t, code, 1, report)
	if at(report, "mcp", "fatal", "code") != "server_unreachable" {
		t.Fatalf("want a server_unreachable finding\n%s", dump(report))
	}
}

// ---- isolation and secrets ----

// homeEntries is what the server's empty home holds: childenv gives Windows
// an AppData directory and nothing else.
func homeEntries() string {
	if runtime.GOOS == "windows" {
		return "1[AppData]"
	}
	return "0[]"
}

// envEcho runs conformance against the env server with the given passEnv and
// returns the echo of its env_probe call for name.
func envEcho(t *testing.T, passEnv []string, name string) string {
	t.Helper()
	p := newProject(t)
	extra := object{}
	if len(passEnv) > 0 {
		extra["passEnv"] = passEnv
	}
	p.manifest(t, p.mcp("env", extra), object{"conformanceExamples": object{"env_probe": object{"text": name}}})
	_, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact, "--profile", "mcp")
	echo, _ := at(probeOf(report, "env_probe", "valid-args"), "structuredContent", "echo").(string)
	if echo == "" {
		t.Fatalf("env_probe returned no echo for %s\n%s", name, dump(report))
	}
	return echo
}

// probeOf returns one probe of a tool's row by kind: valid-args,
// missing-required or unknown-field.
func probeOf(report object, tool, kind string) object {
	probes, _ := at(row(report, tool), "probes").([]any)
	for _, item := range probes {
		if probe, _ := item.(object); probe["kind"] == kind {
			return probe
		}
	}
	return nil
}

// The server sees a variable only when the manifest's passEnv names it, and
// its home is the fresh empty one childenv makes.
func TestServerSeesOnlyThePassEnvNames(t *testing.T) {
	const secretName, secretValue = "RIGHT_AX_TEST_SECRET", "made-up-secret-value"
	const passedName, passedValue = "RIGHT_AX_TEST_PASSED", "made-up-passed-value"
	t.Setenv(secretName, secretValue)
	t.Setenv(passedName, passedValue)
	home := homeEntries()
	if echo := envEcho(t, nil, secretName); echo != "visible=false value= homeEntries="+home {
		t.Fatalf("an unnamed variable reached the server: %q", echo)
	}
	if echo := envEcho(t, []string{passedName}, secretName); echo != "visible=false value= homeEntries="+home {
		t.Fatalf("a variable passEnv does not name reached the server: %q", echo)
	}
	if echo := envEcho(t, []string{passedName}, passedName); echo != "visible=true value="+passedValue+" homeEntries="+home {
		t.Fatalf("a variable passEnv names did not reach the server: %q", echo)
	}
}

// A source URL with a password is refused by name, and the password does not
// reach the output: the host stays, the userinfo is masked.
func TestSourceURLPasswordIsMasked(t *testing.T) {
	const password = "made-up-pass"
	p := newProject(t)
	p.write(t, "marketplace/plugins.json", object{
		"schemaVersion": 1, "name": "right-suite", "owner": object{"name": "Example Labs"},
		"plugins": []object{{
			"name": "pulse", "description": "Message AI chats on paired machines through Pulse chat.",
			"url": "https://user:" + password + "@example.invalid/x.git", "ref": "main",
			"hosts": object{"claude": object{"path": "."}},
		}},
	})
	code, stdout, stderr := run(t, "marketplace", "build", "--sources", filepath.Join(p.repo, "marketplace", "plugins.json"), "--out", p.repo)
	output := stdout + stderr
	if code != 1 || !strings.Contains(output, "must be a public https git URL") || !strings.Contains(output, "***@example.invalid") {
		t.Fatalf("exit %d, want 1 with the refused URL named and masked\n%s", code, output)
	}
	if strings.Contains(output, password) || strings.Contains(output, "user:"+password) {
		t.Fatalf("the password reached the output\n%s", output)
	}
}

// ---- CLI conformance ----

func TestCLIProfile(t *testing.T) {
	declared := object{"commands": []object{{"args": []string{"status"}, "json": true}, {"args": []string{"notes"}}}}
	p := newProject(t)
	p.manifest(t, p.cli("good", declared), object{})
	code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact, "--profile", "cli")
	wantExit(t, code, 0, report)
	for _, id := range []string{"help", "version", "unknown-option", "unknown-command", "command-help: status", "command-json: status", "command-help: notes"} {
		if entry := check(report, id); entry == nil || entry["status"] != "pass" {
			t.Errorf("check %q should pass\n%s", id, dump(at(report, "cli", "checks")))
		}
	}
}

func TestCLIWithUndeclaredCommandsIsUnproven(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.cli("good", nil), object{})
	code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact)
	wantExit(t, code, 3, report)
	if unproven, _ := at(report, "cli", "unproven").([]any); len(unproven) == 0 {
		t.Fatalf("want a stated reason\n%s", dump(report))
	}
}

func TestSloppyCLIFails(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.cli("sloppy", object{"commands": []object{}}), object{})
	code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact)
	wantExit(t, code, 1, report)
	for _, id := range []string{"help", "version", "unknown-option"} {
		if entry := check(report, id); entry == nil || entry["status"] != "fail" {
			t.Errorf("check %q should fail\n%s", id, dump(entry))
		}
	}
}

func TestProfileNeedsItsSurface(t *testing.T) {
	p := newProject(t)
	p.manifest(t, p.cli("good", nil), object{})
	if code, _, _ := run(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact, "--profile", "mcp"); code != 2 {
		t.Fatalf("exit %d, want 2", code)
	}
	if code, _, _ := run(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact, "--profile", "both"); code != 2 {
		t.Fatalf("exit %d, want 2", code)
	}
	if code, _, _ := run(t, "ax", "conformance", p.repo); code != 2 {
		t.Fatalf("no artifact root: exit %d, want 2", code)
	}
}

// right-ax audits itself: its own command line goes through the CLI profile.
func TestRightAxPassesItsOwnCLIProfile(t *testing.T) {
	p := newProject(t)
	var declared []object
	for key, spec := range commands {
		if spec.target != "" {
			declared = append(declared, object{"args": strings.Fields(key)})
		}
	}
	p.manifest(t, object{"cli": object{"command": p.program, "args": []string{selfMarker}, "commands": declared}}, object{})
	code, report := runJSON(t, "ax", "conformance", p.repo, "--artifact-root", p.artifact, "--profile", "cli")
	wantExit(t, code, 0, report)
	if checks, _ := at(report, "cli", "checks").([]any); len(checks) < 4+len(declared) {
		t.Fatalf("want every command checked\n%s", dump(report))
	}
}

// ---- behavioural ----

const goal = "Save a note that says: buy milk"

func scenario(expected object) object {
	return object{
		"scenarioId": "save-note", "goal": goal, "allowedOperations": []string{"write_note"},
		"budgets": object{"maxToolCalls": 3, "maxContextTokens": 1000}, "expected": expected,
	}
}

func (p *project) matrix(adapterKind string, judge bool) object {
	adapter := func(id string) object {
		return object{"id": id, "model": id + "-model", "version": "1", "command": p.absolute, "args": []string{fixture.Marker, adapterKind}}
	}
	matrix := object{
		"adapters": []object{adapter("agent-one"), adapter("agent-two")}, "trialsPerAgent": 5,
		"limits":   object{"timeoutMs": 60000, "maxToolCalls": 5, "maxTokens": 1000, "maxCostUsd": 1},
		"verifier": object{"command": p.absolute, "args": []string{fixture.Marker, "verifier"}},
	}
	if judge {
		matrix["judge"] = object{"command": p.absolute, "args": []string{fixture.Marker, "judge"}}
	}
	return matrix
}

func runBehavioral(t *testing.T, adapterKind string, judge bool, expected object) (int, object) {
	t.Helper()
	p := newProject(t)
	p.manifest(t, object{}, object{"matrix": p.matrix(adapterKind, judge), "gates": object{"behavioral": "hard"}})
	p.write(t, "ax/scenarios/save-note.json", scenario(expected))
	return runJSON(t, "ax", "behavioral", p.repo, "--matrix", "--artifact-root", p.artifact)
}

var savedState = object{"noteSaved": true, "note": goal}

func TestMatrixPassesWhenTheVerifierConfirmsTheState(t *testing.T) {
	code, report := runBehavioral(t, "adapter", false, object{"finalState": savedState, "requiredClaims": []string{"saved the note"}, "requiredOperations": []string{"write_note"}})
	wantExit(t, code, 0, report)
	if at(report, "provenBy") != "real-matrix" || at(report, "claimBoundary") != "PROVEN" || at(report, "passPowerK", "value") != float64(1) {
		t.Fatalf("want a proven matrix with pass^k of 1\n%s", dump(report))
	}
	if trials, _ := at(report, "trials", 0, "trials").([]any); len(trials) != 10 {
		t.Fatalf("want 2 agents x 5 trials\n%s", dump(report))
	}
}

func TestAgentThatOnlyClaimsSuccessFails(t *testing.T) {
	// The lazy adapter returns the same answer and operations and writes
	// nothing: only the verifier's own reading of the workspace can tell.
	code, report := runBehavioral(t, "adapter-lazy", false, object{"finalState": savedState})
	wantExit(t, code, 1, report)
	if at(report, "trials", 0, "trials", 0, "status") != "fail" {
		t.Fatalf("want failing trials\n%s", dump(report))
	}
}

func TestAdapterIsBlind(t *testing.T) {
	// The peeking adapter exits 9 when it sees no expectations, no repository
	// path, no scripted fixture and no secret from the parent environment.
	t.Setenv("RIGHT_AX_TEST_SECRET", "must-not-reach-the-agent")
	code, report := runBehavioral(t, "adapter-peeking", false, object{"finalState": savedState})
	if code == 0 {
		t.Fatalf("a run whose every trial errored must not pass\n%s", dump(report))
	}
	trials, _ := at(report, "trials", 0, "trials").([]any)
	if len(trials) == 0 {
		t.Fatalf("no trials\n%s", dump(report))
	}
	for _, trial := range trials {
		if at(trial, "error") == nil || at(trial, "status") == "pass" {
			t.Fatalf("the adapter saw something it must not\n%s", dump(trial))
		}
	}
}

func TestRewordedClaimNeedsAJudge(t *testing.T) {
	expected := object{"finalState": savedState, "requiredClaims": []string{"the note was stored"}}
	code, report := runBehavioral(t, "adapter", false, expected)
	wantExit(t, code, 1, report)
	code, report = runBehavioral(t, "adapter", true, expected)
	wantExit(t, code, 0, report)
}

func TestStubRunIsNeverAPass(t *testing.T) {
	p := newProject(t)
	p.manifest(t, object{}, object{"gates": object{"behavioral": "hard"}})
	item := scenario(object{"finalState": object{"noteSaved": true}})
	item["fixture"] = object{"stub": object{"trial": object{"operations": []string{"write_note"}, "reasonCodes": []string{}, "finalState": object{"noteSaved": true}, "answer": "saved"}}}
	p.write(t, "ax/scenarios/save-note.json", item)
	code, report := runJSON(t, "ax", "behavioral", p.repo)
	wantExit(t, code, 3, report)
	if at(report, "provenBy") != "stub" || at(report, "claimBoundary") != "UNPROVEN" {
		t.Fatalf("want an unproven stub run\n%s", dump(report))
	}
}

func TestNoScenariosFails(t *testing.T) {
	p := newProject(t)
	p.manifest(t, object{}, object{"gates": object{"behavioral": "hard"}})
	code, report := runJSON(t, "ax", "behavioral", p.repo)
	wantExit(t, code, 1, report)
}

// ---- report ----

func TestReport(t *testing.T) {
	good := newProject(t)
	good.manifest(t, good.cli("good", object{"commands": []object{{"args": []string{"status"}, "json": true}}}), object{})
	code, report := runJSON(t, "ax", "report", good.repo, "--artifact-root", good.artifact)
	wantExit(t, code, 0, report)
	if at(report, "gateResult") != "pass" || at(report, "signoff") != nil || at(report, "gates", "static", "status") != "not-run" {
		t.Fatalf("unexpected scorecard\n%s", dump(report))
	}
	code, sarif := runJSON(t, "ax", "report", good.repo, "--artifact-root", good.artifact, "--format", "sarif")
	if results, _ := at(sarif, "runs", 0, "results").([]any); code != 0 || len(results) != 0 {
		t.Fatalf("a passing report must have no SARIF results (exit %d)\n%s", code, dump(sarif))
	}

	bad := newProject(t)
	bad.manifest(t, bad.cli("sloppy", object{"commands": []object{}}), object{"gates": object{"conformance": "report-only"}})
	code, report = runJSON(t, "ax", "report", bad.repo, "--artifact-root", bad.artifact)
	wantExit(t, code, 1, report)
	if at(report, "gates", "conformance", "status") != "report-only-failing" {
		t.Fatalf("a report-only gate must still show its failure\n%s", dump(report))
	}
	_, sarif = runJSON(t, "ax", "report", bad.repo, "--artifact-root", bad.artifact, "--format", "sarif")
	if results, _ := at(sarif, "runs", 0, "results").([]any); len(results) == 0 {
		t.Fatalf("a failing report must have SARIF results\n%s", dump(sarif))
	}

	unproven := newProject(t)
	unproven.manifest(t, unproven.cli("good", nil), object{})
	code, stdout, _ := run(t, "ax", "report", unproven.repo, "--artifact-root", unproven.artifact, "--format", "markdown")
	if code != 3 || !strings.Contains(stdout, "**UNPROVEN**") || !strings.Contains(stdout, "## Unproven") {
		t.Fatalf("exit %d\n%s", code, stdout)
	}

	empty := newProject(t)
	empty.manifest(t, object{}, object{"gates": object{}})
	code, report = runJSON(t, "ax", "report", empty.repo)
	wantExit(t, code, 1, report)
	if at(report, "fatal", "code") != "no_gates_executed" {
		t.Fatalf("a report with no gate in it is not a pass\n%s", dump(report))
	}
}
