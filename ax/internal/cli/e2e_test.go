package cli

// End-to-end tests (OD-24). Every test runs right-ax's own command line
// against real child processes: the test binary re-executed as an MCP
// server, a command-line program, an agent adapter, a verifier or a judge
// (internal/fixture), and as right-ax itself.

import (
	"bytes"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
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

// ---- shared helpers for the plugin, adopt, ownership and marketplace journeys ----

const (
	scrapeDescription = "Scrape web pages into clean markdown with the scraperight CLI; use when the user asks to scrape a URL, crawl a site, or extract page content."
	pulseDescription  = "Message AI chats on paired machines through Pulse chat; use when the user mentions another machine, the Dell/Mac, a chat elsewhere, or asks to tell/ask a session on another computer."
	portableSchema    = "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json"
	mcpSchema         = "https://agent-plugins.org/schemas/1.1.0/mcp.schema.json"
	scenarioJSON      = `{"scenarioId":"save-note"}`
)

// putBytes writes data to dir/rel, creating the folders on the way.
func putBytes(t *testing.T, dir, rel string, data []byte) {
	t.Helper()
	target := filepath.Join(dir, filepath.FromSlash(rel))
	if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(target, data, 0o644); err != nil {
		t.Fatal(err)
	}
}

// putJSON writes value as indented JSON to dir/rel.
func putJSON(t *testing.T, dir, rel string, value any) {
	t.Helper()
	data, err := json.MarshalIndent(value, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	putBytes(t, dir, rel, data)
}

// manifestJSON encodes an object from alternating keys and values.
func manifestJSON(t *testing.T, fields ...any) []byte {
	t.Helper()
	out := object{}
	for index := 0; index+1 < len(fields); index += 2 {
		out[fields[index].(string)] = fields[index+1]
	}
	data, err := json.Marshal(out)
	if err != nil {
		t.Fatal(err)
	}
	return data
}

// readJSON reads a JSON object the program wrote.
func readJSON(t *testing.T, path string) object {
	t.Helper()
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var out object
	if err := json.Unmarshal(data, &out); err != nil {
		t.Fatalf("%s is not a JSON object: %v", path, err)
	}
	return out
}

func mustExist(t *testing.T, path string) {
	t.Helper()
	if _, err := os.Stat(path); err != nil {
		t.Fatalf("%s should exist: %v", path, err)
	}
}

func mustNotExist(t *testing.T, path string) {
	t.Helper()
	if _, err := os.Stat(path); err == nil {
		t.Fatalf("%s should not exist", path)
	}
}

// expectAt reports a mismatch at a path inside a JSON report.
func expectAt(t *testing.T, root object, want any, path ...any) {
	t.Helper()
	if got := at(root, path...); got != want {
		t.Errorf("%v: got %v, want %v\n%s", path, got, want, dump(root))
	}
}

// listLen is the number of items in a JSON array, 0 for anything else.
func listLen(value any) int {
	items, _ := value.([]any)
	return len(items)
}

// ruleFinding returns the first finding with ruleId in a findings array, or nil.
func ruleFinding(findings any, ruleID string) object {
	items, _ := findings.([]any)
	for _, item := range items {
		if entry, _ := item.(object); entry["ruleId"] == ruleID {
			return entry
		}
	}
	return nil
}

// wantRule fails unless findings holds ruleID at severity, with evidence containing text.
func wantRule(t *testing.T, findings any, ruleID, severity, text string) {
	t.Helper()
	entry := ruleFinding(findings, ruleID)
	if entry == nil || entry["severity"] != severity || !strings.Contains(fmt.Sprint(entry["evidence"]), text) {
		t.Fatalf("want a %s %s finding with evidence %q\n%s", severity, ruleID, text, dump(findings))
	}
}

// codesOf joins the code of each finding in an adopt findings array.
func codesOf(findings any) string {
	items, _ := findings.([]any)
	codes := []string{}
	for _, item := range items {
		entry, _ := item.(object)
		codes = append(codes, fmt.Sprint(entry["code"]))
	}
	return strings.Join(codes, ",")
}

// makeLink creates a symbolic link, which these journeys need.
func makeLink(t *testing.T, target, link string) {
	t.Helper()
	if err := os.Symlink(target, link); err != nil {
		t.Fatal("this journey needs symlink support: " + err.Error())
	}
}

// repoWithFiles creates a folder holding the given files (relative path to text).
func repoWithFiles(t *testing.T, files map[string]string) string {
	t.Helper()
	dir := t.TempDir()
	for rel, text := range files {
		putBytes(t, dir, rel, []byte(text))
	}
	return dir
}

// gitIn runs git in dir under a fixed identity and returns its trimmed stdout.
func gitIn(t *testing.T, dir string, args ...string) string {
	t.Helper()
	full := append([]string{"-c", "user.name=AX test", "-c", "user.email=test@example.invalid", "-c", "core.autocrlf=false", "-c", "commit.gpgsign=false"}, args...)
	command := exec.Command("git", full...)
	command.Dir = dir
	var stdout, stderr bytes.Buffer
	command.Stdout = &stdout
	command.Stderr = &stderr
	if err := command.Run(); err != nil {
		t.Fatalf("git %s: %v\n%s", strings.Join(args, " "), err, stderr.String())
	}
	return strings.TrimSpace(stdout.String())
}

// isolateGit keeps the developer's git configuration out of the commits the journeys make.
func isolateGit(t *testing.T) {
	t.Helper()
	config := filepath.Join(t.TempDir(), "gitconfig")
	if err := os.WriteFile(config, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("GIT_CONFIG_GLOBAL", config)
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
}

// ---- plugin init and plugin validate ----
//
// Each journey scaffolds a folder with right-ax plugin init, or writes the
// files it needs, and asserts on the exit code and on the findings or files
// the program produced.

func pluginInit(t *testing.T, dir string, args ...string) (int, string, string) {
	t.Helper()
	return run(t, append([]string{"plugin", "init", dir}, args...)...)
}

// initPlugin scaffolds a new folder with plugin init, which must succeed.
func initPlugin(t *testing.T, args ...string) string {
	t.Helper()
	dir := t.TempDir()
	if code, stdout, stderr := pluginInit(t, dir, args...); code != 0 {
		t.Fatalf("plugin init %s: exit %d\nstdout: %s\nstderr: %s", strings.Join(args, " "), code, stdout, stderr)
	}
	return dir
}

// initScraperight scaffolds the CLI-skill plugin most journeys start from.
func initScraperight(t *testing.T, extra ...string) string {
	t.Helper()
	args := append([]string{"--cli", "scraperight", "--skill-description", scrapeDescription, "--version", "0.1.0"}, extra...)
	return initPlugin(t, args...)
}

// initPulseHooks scaffolds a CLI-skill plugin whose one Stop hook runs the tool.
func initPulseHooks(t *testing.T) string {
	t.Helper()
	return initPlugin(t, "--cli", "pulse", "--skill-description", pulseDescription, "--hook-args", "chat claude-hook", "--hook-events", "Stop")
}

// skillText is a SKILL.md whose frontmatter names the skill folder.
func skillText(name, description string) string {
	return "---\nname: " + name + "\ndescription: " + description + "\n---\n\n# Skill\n"
}

func validatePlugin(t *testing.T, dir string) (int, object) {
	t.Helper()
	return runJSON(t, "plugin", "validate", dir)
}

// pluginRoot is a folder holding a minimal valid plugin.json.
func pluginRoot(t *testing.T) string {
	t.Helper()
	dir := t.TempDir()
	putBytes(t, dir, "plugin.json", manifestJSON(t, "$schema", portableSchema, "name", "ok-name"))
	return dir
}

// serverWith is a stdio MCP server entry with extra fields laid over it.
func serverWith(extra object) object {
	server := object{"type": "stdio", "command": "node"}
	for key, value := range extra {
		server[key] = value
	}
	return server
}

// mcpPlugin is a pluginRoot whose mcp.json declares one server.
func mcpPlugin(t *testing.T, server object) string {
	t.Helper()
	dir := pluginRoot(t)
	putJSON(t, dir, "mcp.json", object{"$schema": mcpSchema, "mcpServers": object{"main": server}})
	return dir
}

func TestPluginInitScaffoldsAPortablePluginThatValidates(t *testing.T) {
	dir := initScraperight(t, "--commands", "scrape,crawl")
	for _, rel := range []string{"plugin.json", "skills/scraperight/SKILL.md", ".claude-plugin/plugin.json", ".codex-plugin/plugin.json"} {
		mustExist(t, filepath.Join(dir, filepath.FromSlash(rel)))
	}
	mustNotExist(t, filepath.Join(dir, "mcp.json"))
	mustNotExist(t, filepath.Join(dir, "hooks"))
	portable := readJSON(t, filepath.Join(dir, "plugin.json"))
	claude := readJSON(t, filepath.Join(dir, ".claude-plugin", "plugin.json"))
	codex := readJSON(t, filepath.Join(dir, ".codex-plugin", "plugin.json"))
	if portable["$schema"] != portableSchema || portable["name"] != "scraperight" || portable["description"] != scrapeDescription {
		t.Fatalf("plugin.json\n%s", dump(portable))
	}
	if claude["name"] != "scraperight" || claude["version"] != "0.1.0" || codex["skills"] != "./skills/" {
		t.Fatalf("host manifests\n%s\n%s", dump(claude), dump(codex))
	}
	code, report := validatePlugin(t, dir)
	wantExit(t, code, 0, report)
	if at(report, "layout") != "portable" || listLen(at(report, "findings")) != 0 {
		t.Fatalf("want a portable layout and no findings\n%s", dump(report))
	}
}

func TestPluginInitAddsMCPJSONWhenAsked(t *testing.T) {
	dir := initScraperight(t, "--mcp-command", "scraperight serve --stdio")
	mustExist(t, filepath.Join(dir, "mcp.json"))
	code, report := validatePlugin(t, dir)
	wantExit(t, code, 0, report)
}

func TestPluginInitRefusesAnExistingManifestUnlessForced(t *testing.T) {
	dir := initScraperight(t)
	code, _, stderr := pluginInit(t, dir, "--cli", "scraperight", "--skill-description", scrapeDescription)
	if code != 2 || !strings.Contains(stderr, "already exists; pass --force") {
		t.Fatalf("exit %d, stderr %q", code, stderr)
	}
	code, stdout, stderr := pluginInit(t, dir, "--cli", "scraperight", "--skill-description", scrapeDescription, "--force")
	if code != 0 || !strings.Contains(stdout, "wrote") {
		t.Fatalf("--force: exit %d, stdout %q, stderr %q", code, stdout, stderr)
	}
}

func TestPluginInitRefusesADescriptionThatFailsTheGateAndWritesNothing(t *testing.T) {
	dir := t.TempDir()
	code, _, stderr := pluginInit(t, dir, "--cli", "scraperight", "--skill-description", "A widget tool.")
	if code != 2 || !strings.Contains(stderr, "description gate") {
		t.Fatalf("exit %d, stderr %q", code, stderr)
	}
	mustNotExist(t, filepath.Join(dir, "plugin.json"))
	mustNotExist(t, filepath.Join(dir, "skills"))
}

func TestPluginInitRefusesBadInputsByName(t *testing.T) {
	cases := []struct {
		name    string
		args    []string
		message string
	}{
		{"no skill description", []string{"--cli", "scraperight"}, "skill description"},
		{"a path as the program", []string{"--cli", "../scraperight", "--skill-description", scrapeDescription}, "bare program name"},
		{"a skill name that is not kebab-case", []string{"--cli", "scraperight", "--skill-description", scrapeDescription, "--skill-name", "../x"}, "kebab-case"},
		{"hooks without a cli", []string{"--hook-args", "chat claude-hook"}, "--cli"},
		{"hook args with a shell operator", []string{"--cli", "pulse", "--skill-description", pulseDescription, "--hook-args", "hook; rm -rf ."}, "plain words"},
		{"an unknown hook event", []string{"--cli", "pulse", "--skill-description", pulseDescription, "--hook-args", "chat claude-hook", "--hook-events", "NotAnEvent"}, "unknown hook event"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			code, _, stderr := pluginInit(t, t.TempDir(), c.args...)
			if code != 2 || !strings.Contains(stderr, c.message) {
				t.Fatalf("exit %d, want 2 with %q in stderr; stderr %q", code, c.message, stderr)
			}
		})
	}
}

func TestPluginInitLegacyScaffoldWritesTwoFiles(t *testing.T) {
	dir := t.TempDir()
	code, stdout, stderr := pluginInit(t, dir, "--name", "widget-tool", "--description", scrapeDescription)
	if code != 0 || !strings.Contains(stdout, "wrote 2 file(s)") {
		t.Fatalf("exit %d, stdout %q, stderr %q", code, stdout, stderr)
	}
	mustNotExist(t, filepath.Join(dir, ".claude-plugin"))
}

func TestPluginInitCarriesThePackageJSONMetadata(t *testing.T) {
	dir := t.TempDir()
	putBytes(t, dir, "package.json", []byte(`{"name":"@o/widget","author":{"name":"A","extra":1},"repository":{"type":"git","url":"https://example.test/r.git"}}`))
	if code, stdout, stderr := pluginInit(t, dir, "--cli", "widget", "--skill-description", scrapeDescription); code != 0 {
		t.Fatalf("exit %d, stdout %q, stderr %q", code, stdout, stderr)
	}
	code, report := validatePlugin(t, dir)
	wantExit(t, code, 0, report)
	if repo := readJSON(t, filepath.Join(dir, ".claude-plugin", "plugin.json"))["repository"]; repo != "https://example.test/r.git" {
		t.Fatalf("repository is %v", repo)
	}
}

func TestPluginInitHookScaffoldValidatesCleanly(t *testing.T) {
	dir := initPulseHooks(t)
	mustExist(t, filepath.Join(dir, "hooks", "run-pulse.sh"))
	script, err := os.ReadFile(filepath.Join(dir, "hooks", "run-pulse.sh"))
	if err != nil {
		t.Fatal(err)
	}
	for _, want := range []string{"command -v pulse", "exec pulse chat claude-hook"} {
		if !strings.Contains(string(script), want) {
			t.Fatalf("run-pulse.sh lacks %q:\n%s", want, script)
		}
	}
	hooks, _ := at(readJSON(t, filepath.Join(dir, "hooks", "hooks.json")), "hooks").(object)
	if len(hooks) != 1 || hooks["Stop"] == nil {
		t.Fatalf("want only the Stop event, got %v", hooks)
	}
	code, report := validatePlugin(t, dir)
	wantExit(t, code, 0, report)
	if listLen(at(report, "findings")) != 0 {
		t.Fatalf("a scaffolded hook should carry no findings\n%s", dump(report))
	}
}

func TestPluginValidateRejectsAManifestThatBreaksTheSchema(t *testing.T) {
	cases := []struct {
		name     string
		text     []byte
		ruleID   string
		evidence string
	}{
		{"name with a double dash", manifestJSON(t, "$schema", portableSchema, "name", "bad--name"), "plugin-json-schema", "$.name"},
		{"no schema declared", manifestJSON(t, "name", "ok-name"), "plugin-json-schema", "missing required property $schema"},
		{"a null document", []byte("null"), "plugin-json-schema", "expected type object"},
		{"a schema from the 1.0.0 set", manifestJSON(t, "$schema", "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json", "name", "ok-name"), "agent-plugins-version", "1.0.0/plugin.schema.json"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			dir := t.TempDir()
			putBytes(t, dir, "plugin.json", c.text)
			code, report := validatePlugin(t, dir)
			wantExit(t, code, 1, report)
			wantRule(t, at(report, "findings"), c.ruleID, "error", c.evidence)
		})
	}
}

func TestPluginValidateTreatsAnUnknownManifestFieldAsInformation(t *testing.T) {
	dir := t.TempDir()
	putBytes(t, dir, "plugin.json", manifestJSON(t, "$schema", portableSchema, "name", "ok-name", "totallyUnknownField", true))
	code, report := validatePlugin(t, dir)
	wantExit(t, code, 0, report)
	wantRule(t, at(report, "findings"), "plugin-json-schema", "info", "unexpected property totallyUnknownField")
}

func TestPluginValidateRefusesPathsThatLeaveThePlugin(t *testing.T) {
	cases := []struct {
		name     string
		server   object
		evidence string
	}{
		{"cwd climbs out of the plugin root", object{"cwd": "${PLUGIN_ROOT}/../../etc"}, ".cwd"},
		{"drive-relative cwd", object{"cwd": "C:escape-from-root"}, "drive-relative"},
		{"argument climbs out", object{"args": []any{"../../outside/server.mjs"}}, "traversal"},
		{"absolute argument", object{"args": []any{"/etc/passwd"}}, "absolute path"},
		{"UNC argument", object{"args": []any{`\\evil-host\share\server.mjs`}}, "UNC path"},
		{"command climbs out", object{"command": "../../outside/node"}, ".command"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			code, report := validatePlugin(t, mcpPlugin(t, serverWith(c.server)))
			wantExit(t, code, 1, report)
			wantRule(t, at(report, "findings"), "plugin-path-containment", "error", c.evidence)
		})
	}
}

func TestPluginValidateResolvesARelativeTargetBeforeCheckingPaths(t *testing.T) {
	dir := mcpPlugin(t, serverWith(object{"cwd": "${PLUGIN_ROOT}/../../etc"}))
	t.Chdir(filepath.Dir(dir))
	code, report := validatePlugin(t, filepath.Base(dir))
	wantExit(t, code, 1, report)
	wantRule(t, at(report, "findings"), "plugin-path-containment", "error", ".cwd")
}

func TestPluginValidateAcceptsContainedPaths(t *testing.T) {
	bareArg := mcpPlugin(t, serverWith(object{"args": []any{"server.mjs", "--flag"}}))
	dataDir := mcpPlugin(t, serverWith(object{"args": []any{"server.mjs"}, "env": object{"DATA_DIR": "${PLUGIN_DATA}/cache"}}))
	for _, dir := range []string{bareArg, dataDir} {
		code, report := validatePlugin(t, dir)
		wantExit(t, code, 0, report)
	}
}

func TestPluginValidateRefusesSymlinksThatEscape(t *testing.T) {
	t.Run("directory", func(t *testing.T) {
		outside := t.TempDir()
		putBytes(t, outside, "server.mjs", []byte("// outside\n"))
		dir := mcpPlugin(t, serverWith(object{"args": []any{"linked/server.mjs"}}))
		makeLink(t, outside, filepath.Join(dir, "linked"))
		code, report := validatePlugin(t, dir)
		wantExit(t, code, 1, report)
		wantRule(t, at(report, "findings"), "plugin-path-containment", "error", "symlink")
	})
	t.Run("file", func(t *testing.T) {
		outside := t.TempDir()
		putBytes(t, outside, "server.mjs", []byte("// outside\n"))
		dir := mcpPlugin(t, serverWith(object{"args": []any{"file-link.mjs"}}))
		makeLink(t, filepath.Join(outside, "server.mjs"), filepath.Join(dir, "file-link.mjs"))
		code, report := validatePlugin(t, dir)
		wantExit(t, code, 1, report)
		wantRule(t, at(report, "findings"), "plugin-path-containment", "error", "symlink")
	})
}

func TestPluginValidateKeepsLiteralSecretsOutOfTheReport(t *testing.T) {
	const literal = "sk-live-abcdef123456"
	for _, env := range []object{{"MEMBRANE_TOKEN": literal}, {"AUTH_HEADER": "Bearer " + literal}} {
		code, report := validatePlugin(t, mcpPlugin(t, serverWith(object{"env": env})))
		wantExit(t, code, 1, report)
		wantRule(t, at(report, "findings"), "plugin-metadata-literal-secret", "error", "<redacted>")
		if strings.Contains(dump(report), literal) {
			t.Fatalf("the literal secret reached the report\n%s", dump(report))
		}
	}
}

func TestPluginValidateRefusesLoopbackEndpoints(t *testing.T) {
	for _, endpoint := range []string{"http://127.0.0.1:8123/mcp", "http://localhost:3000", "127.0.0.1:9000", "ws://[::1]:4000/x"} {
		t.Run(endpoint, func(t *testing.T) {
			code, report := validatePlugin(t, mcpPlugin(t, serverWith(object{"args": []any{"--endpoint", endpoint}})))
			wantExit(t, code, 1, report)
			wantRule(t, at(report, "findings"), "plugin-metadata-loopback-endpoint", "error", "")
		})
	}
}

func TestPluginValidateAcceptsEnvReferencesAndProse(t *testing.T) {
	dir := mcpPlugin(t, serverWith(object{"env": object{"MEMBRANE_TOKEN": "${MEMBRANE_TOKEN}", "AUTH_HEADER": "Bearer ${MEMBRANE_TOKEN}", "API_KEY": "MEMBRANE_API_KEY", "ENDPOINT": "${MEMBRANE_ENDPOINT}"}}))
	putBytes(t, dir, "plugin.json", manifestJSON(t, "$schema", portableSchema, "name", "ok-name", "description", "Talks to the local app on localhost at runtime."))
	code, report := validatePlugin(t, dir)
	wantExit(t, code, 0, report)
}

func TestPluginValidateLintsHostManifestsToo(t *testing.T) {
	dir := t.TempDir()
	putBytes(t, dir, ".claude-plugin/plugin.json", []byte(`{"name":"ok-name","mcpServers":{"m":{"url":"http://localhost:8080/mcp"}}}`))
	code, report := validatePlugin(t, dir)
	wantExit(t, code, 1, report)
	wantRule(t, at(report, "findings"), "plugin-metadata-loopback-endpoint", "error", "")
}

func TestPluginValidateReadsEachHostLayout(t *testing.T) {
	t.Run("claude native", func(t *testing.T) {
		dir := t.TempDir()
		putJSON(t, dir, ".claude-plugin/plugin.json", object{"name": "pulse", "description": "Pulse Chat for Claude Code.", "version": "0.1.0", "author": object{"name": "Orthic Labs"}})
		putBytes(t, dir, "skills/pulse-bridge/SKILL.md", []byte(skillText("pulse-bridge", pulseDescription)))
		code, report := validatePlugin(t, dir)
		wantExit(t, code, 0, report)
		expectAt(t, report, "claude-native", "layout")
	})
	t.Run("codex native", func(t *testing.T) {
		dir := t.TempDir()
		putJSON(t, dir, ".codex-plugin/plugin.json", object{"name": "pulse", "version": "0.1.0", "skills": "./skills/"})
		code, report := validatePlugin(t, dir)
		wantExit(t, code, 0, report)
		expectAt(t, report, "codex-native", "layout")
	})
	t.Run("host manifest name differs from the plugin", func(t *testing.T) {
		dir := initScraperight(t)
		putJSON(t, dir, ".claude-plugin/plugin.json", object{"name": "something-else"})
		code, report := validatePlugin(t, dir)
		wantExit(t, code, 1, report)
		wantRule(t, at(report, "findings"), "plugin-host-name-mismatch", "error", "")
	})
	t.Run("empty folder", func(t *testing.T) {
		code, report := validatePlugin(t, t.TempDir())
		wantExit(t, code, 1, report)
		expectAt(t, report, "none", "layout")
		wantRule(t, at(report, "findings"), "plugin-json-present", "error", "plugin.json")
	})
}

// The skill gate runs on each SKILL.md that plugin validate finds.
func TestPluginValidateGatesEachSkillDescription(t *testing.T) {
	cases := []struct {
		name   string
		text   string
		ruleID string
	}{
		{"too short", skillText("scraperight", "A widget tool."), "skill-description-length"},
		{"opens with a filler phrase", skillText("scraperight", "Use this tool when you need to scrape, crawl, or extract content from sites."), "skill-description-opening"},
		{"placeholder text", skillText("scraperight", "Scrape pages. TODO write trigger text; use when the user asks to scrape, crawl, or extract."), "skill-description-vague"},
		{"filler words", skillText("scraperight", "Scrape pages and more; use when the user asks to scrape, crawl, or extract content."), "skill-description-vague"},
		{"no trigger phrase", skillText("scraperight", "Scrape web pages into clean markdown and structured data for downstream agents."), "skill-description-triggers"},
		{"unquoted colon", skillText("scraperight", "Scrape pages: use when the user asks to scrape a URL, crawl a site, or extract page content."), "skill-description-yaml"},
		{"block scalar", "---\nname: scraperight\ndescription: >\n  " + scrapeDescription + "\n---\n\n# Skill\n", "skill-description-one-line"},
		{"no frontmatter", "# no frontmatter\n", "skill-frontmatter"},
		{"name differs from the folder", skillText("other", scrapeDescription), "skill-frontmatter"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			dir := initScraperight(t)
			putBytes(t, dir, "skills/scraperight/SKILL.md", []byte(c.text))
			code, report := validatePlugin(t, dir)
			wantExit(t, code, 1, report)
			wantRule(t, at(report, "findings"), c.ruleID, "error", "")
		})
	}
}

func TestPluginValidateAcceptsACRLFSkill(t *testing.T) {
	dir := initScraperight(t)
	putBytes(t, dir, "skills/scraperight/SKILL.md", []byte("---\r\nname: scraperight\r\ndescription: "+scrapeDescription+"\r\n---\r\n\r\n# Skill\r\n"))
	code, report := validatePlugin(t, dir)
	wantExit(t, code, 0, report)
}

func TestPluginValidateNeedsSkillMarkdownInEachSkillFolder(t *testing.T) {
	dir := initScraperight(t)
	if err := os.MkdirAll(filepath.Join(dir, "skills", "empty"), 0o755); err != nil {
		t.Fatal(err)
	}
	code, report := validatePlugin(t, dir)
	wantExit(t, code, 1, report)
	wantRule(t, at(report, "findings"), "plugin-skill-file", "error", "SKILL.md")
}

func TestPluginValidateHookFindings(t *testing.T) {
	cases := []struct {
		name         string
		hooks        string // replaces hooks/hooks.json when set
		script       string // replaces hooks/run-pulse.sh when set
		removeScript bool
		exit         int
		ruleID       string
		severity     string
		evidence     string
	}{
		{name: "script missing", removeScript: true, exit: 1, ruleID: "hooks-script-missing", severity: "error", evidence: "run-pulse.sh"},
		{name: "script climbs out of the plugin", hooks: `{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"sh \"${CLAUDE_PLUGIN_ROOT}/../evil.sh\"","timeout":10}]}]}}`, exit: 1, ruleID: "hooks-script-containment", severity: "error"},
		{name: "absolute program path", hooks: `{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"/Users/someone/bin/tool hook","timeout":10}]}]}}`, exit: 1, ruleID: "hooks-absolute-path", severity: "error"},
		{name: "home path inside the script", script: "#!/bin/sh\nexec /Users/someone/bin/tool\n", exit: 1, ruleID: "hooks-absolute-path", severity: "error", evidence: "run-pulse.sh"},
		{name: "secret in the command", hooks: `{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"sh \"${CLAUDE_PLUGIN_ROOT}/hooks/run-pulse.sh\" claude-hook --token=abcdefghijkl12345","timeout":10}]}]}}`, exit: 1, ruleID: "hooks-secret", severity: "error"},
		{name: "secret in the script", script: "#!/bin/sh\nexport API_KEY=abcdefgh12345678\nexec pulse chat claude-hook\n", exit: 1, ruleID: "hooks-secret", severity: "error"},
		{name: "install location probe is allowed", script: "#!/bin/sh\n[ -x /Applications/Tool.app/Contents/Helpers/tool ] && exec /Applications/Tool.app/Contents/Helpers/tool hook\nexit 0\n", exit: 0},
		{name: "bare program name is information", hooks: `{"hooks":{"SessionStart":[{"matcher":"startup","hooks":[{"type":"command","command":"legion-hook","timeout":10}]}]}}`, exit: 0, ruleID: "hooks-path-binary", severity: "info", evidence: "legion-hook"},
		{name: "unknown event is information", hooks: `{"hooks":{"FutureEvent":[{"hooks":[{"type":"command","command":"sh \"${CLAUDE_PLUGIN_ROOT}/hooks/run-pulse.sh\" claude-hook","timeout":10}]}]}}`, exit: 0, ruleID: "hooks-event", severity: "info", evidence: "FutureEvent"},
		{name: "malformed JSON", hooks: "{ not json", exit: 1, ruleID: "hooks-json-parse", severity: "error"},
		{name: "event value is not an array", hooks: `{"hooks":{"Stop":{"not":"an array"}}}`, exit: 1, ruleID: "hooks-json-schema", severity: "error"},
		{name: "prompt hook type", hooks: `{"hooks":{"Stop":[{"hooks":[{"type":"prompt","command":"x"}]}]}}`, exit: 1, ruleID: "hooks-json-schema", severity: "error"},
		{name: "negative timeout", hooks: `{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"pulse chat claude-hook","timeout":-1}]}]}}`, exit: 1, ruleID: "hooks-json-schema", severity: "error"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			dir := initPulseHooks(t)
			if c.hooks != "" {
				putBytes(t, dir, "hooks/hooks.json", []byte(c.hooks))
			}
			if c.script != "" {
				putBytes(t, dir, "hooks/run-pulse.sh", []byte(c.script))
			}
			if c.removeScript {
				if err := os.Remove(filepath.Join(dir, "hooks", "run-pulse.sh")); err != nil {
					t.Fatal(err)
				}
			}
			code, report := validatePlugin(t, dir)
			wantExit(t, code, c.exit, report)
			if c.ruleID != "" {
				wantRule(t, at(report, "findings"), c.ruleID, c.severity, c.evidence)
			}
		})
	}
}

// ---- adopt ----

func TestAdoptWritesAManifestFromTheRepository(t *testing.T) {
	dir := repoWithFiles(t, map[string]string{
		"ax/scenarios/save-note.json": scenarioJSON,
		"package.json":                `{"name":"@acme/tool","bin":{"z":"./bin/../cli.js","a":"other.js"}}`,
	})
	code, report := runJSON(t, "adopt", dir)
	wantExit(t, code, 0, report)
	expectAt(t, report, ".rightax.json", "written", 0)
	manifest := readJSON(t, filepath.Join(dir, ".rightax.json"))
	expectAt(t, manifest, float64(3), "schemaVersion")
	expectAt(t, manifest, "node", "surfaces", "mcp", "command")
	expectAt(t, manifest, "${ARTIFACT_ROOT}/cli.js", "surfaces", "mcp", "args", 0)
	expectAt(t, manifest, "${ARTIFACT_ROOT}", "surfaces", "mcp", "cwd")
	expectAt(t, manifest, "tool", "plugin", "name")
	expectAt(t, manifest, "ax/scenarios", "ax", "scenariosDir")
	expectAt(t, manifest, "report-only", "ax", "gates", "conformance")
}

func TestAdoptFindsEachScenariosFolder(t *testing.T) {
	for _, dir := range []string{"evals/ax/scenarios", "ax/scenarios", "test/ax/scenarios"} {
		t.Run(dir, func(t *testing.T) {
			repo := repoWithFiles(t, map[string]string{dir + "/save-note.json": scenarioJSON, "package.json": `{"bin":{"cli":"cli.js"}}`})
			code, report := runJSON(t, "adopt", repo, "--dry-run")
			wantExit(t, code, 0, report)
			expectAt(t, report, dir, "manifest", "ax", "scenariosDir")
		})
	}
}

func TestAdoptInfersTheServeCommandFromThePackage(t *testing.T) {
	cases := []struct {
		name  string
		files map[string]string
		want  string
	}{
		{"a string bin is the program", map[string]string{"package.json": `{"bin":"dist/server.js"}`}, "${ARTIFACT_ROOT}/dist/server.js"},
		{"a serve script in the repository wins over bin", map[string]string{"package.json": `{"bin":{"a":"other.js"}}`, "scripts/cortex-mcp.mjs": ""}, "${ARTIFACT_ROOT}/scripts/cortex-mcp.mjs"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			files := map[string]string{"ax/scenarios/save-note.json": scenarioJSON}
			for rel, text := range c.files {
				files[rel] = text
			}
			code, report := runJSON(t, "adopt", repoWithFiles(t, files), "--dry-run")
			wantExit(t, code, 0, report)
			expectAt(t, report, c.want, "manifest", "surfaces", "mcp", "args", 0)
		})
	}
}

func TestAdoptDryRunNamesWhatItCannotInfer(t *testing.T) {
	dir := t.TempDir()
	code, report := runJSON(t, "adopt", dir, "--dry-run")
	wantExit(t, code, 1, report)
	if got := codesOf(at(report, "findings")); got != "no_scenarios_dir,no_serve_command" {
		t.Fatalf("finding codes %q\n%s", got, dump(report))
	}
	if listLen(at(report, "written")) != 0 {
		t.Fatalf("a dry run wrote a file\n%s", dump(report))
	}
	mustNotExist(t, filepath.Join(dir, ".rightax.json"))
}

func TestAdoptRefusesServeArgumentsThatLeaveTheArtifact(t *testing.T) {
	for _, arg := range []string{"/usr/bin/server.mjs", `\\host\share`, `C:\server.mjs`, "../outside.mjs", "dist/../../outside.mjs", ".."} {
		t.Run(arg, func(t *testing.T) {
			dir := repoWithFiles(t, map[string]string{"ax/scenarios/save-note.json": scenarioJSON})
			code, report := runJSON(t, "adopt", dir, "--dry-run", "--serve", "node", "--serve-arg", arg)
			wantExit(t, code, 1, report)
			if got := codesOf(at(report, "findings")); got != "unsafe_serve_arg" {
				t.Fatalf("finding codes %q\n%s", got, dump(report))
			}
			if at(report, "manifest", "surfaces", "mcp") != nil {
				t.Fatalf("an unsafe argument reached the manifest\n%s", dump(report))
			}
		})
	}
}

func TestAdoptRewritesRelativeServeArgumentsIntoTheArtifact(t *testing.T) {
	dir := repoWithFiles(t, map[string]string{"ax/scenarios/save-note.json": scenarioJSON})
	code, report := runJSON(t, "adopt", dir, "--dry-run", "--serve", "node", "--serve-arg", "scripts/{server}.mjs", "--serve-arg", "--stdio", "--serve-arg", `.\dir\`)
	wantExit(t, code, 0, report)
	expectAt(t, report, "${ARTIFACT_ROOT}/scripts/{server}.mjs", "manifest", "surfaces", "mcp", "args", 0)
	expectAt(t, report, "--stdio", "manifest", "surfaces", "mcp", "args", 1)
	expectAt(t, report, "${ARTIFACT_ROOT}/dir/", "manifest", "surfaces", "mcp", "args", 2)
}

// ---- ownership review ----

const (
	ownCatalogPath = "rightkit/crates/rightkit-ownership/catalog/ownership-catalog.json"
	ownReadmePath  = "rightkit/packages/oauth/README.md"
	ownChangedPath = "rightkit/packages/oauth/src/signin.mjs"
	ownCatalog     = `{"schema":1,"capabilities":[{"package":"rightkit-oauth","capability":"oauth-sign-in","summary":"OAuth flow","fingerprints":[{"id":"oauth.source.flow","type":"source","pattern":"device_flow"}]}]}`
	ownReadme      = "# OAuth API\nUse shared device-flow helper.\n"
	ownBefore      = "fn login() { shared_oauth(); }\n"
	ownAfter       = "fn login() { local_device_flow(); }\n"
)

// ownershipRepo is a git repository with a base commit and a head commit; only
// the changed file differs between them. It returns the folder and both commits.
func ownershipRepo(t *testing.T, catalog, readme, before, after string) (string, string, string) {
	t.Helper()
	isolateGit(t)
	dir := t.TempDir()
	gitIn(t, dir, "init", "-q")
	putBytes(t, dir, ownCatalogPath, []byte(catalog))
	putBytes(t, dir, ownReadmePath, []byte(readme))
	putBytes(t, dir, ownChangedPath, []byte(before))
	gitIn(t, dir, "add", ".")
	gitIn(t, dir, "commit", "-qm", "base")
	base := gitIn(t, dir, "rev-parse", "HEAD")
	putBytes(t, dir, ownChangedPath, []byte(after))
	gitIn(t, dir, "add", ".")
	gitIn(t, dir, "commit", "-qm", "head")
	return dir, base, gitIn(t, dir, "rev-parse", "HEAD")
}

// preparePacket writes a packet for the range to a fresh file and returns its path and contents.
func preparePacket(t *testing.T, dir, base, head string) (string, object) {
	t.Helper()
	path := filepath.Join(t.TempDir(), "packet.json")
	if code, stdout, stderr := run(t, "ownership-review", "prepare", dir, "--base", base, "--head", head, "--out", path); code != 0 {
		t.Fatalf("prepare: exit %d\n%s%s", code, stdout, stderr)
	}
	return path, readJSON(t, path)
}

func TestOwnershipPrepareBuildsABoundedAdvisoryPacket(t *testing.T) {
	dir, base, head := ownershipRepo(t, ownCatalog, ownReadme, ownBefore, ownAfter)
	code, packet := runJSON(t, "ownership-review", "prepare", dir, "--base", base, "--head", head)
	wantExit(t, code, 0, packet)
	expectAt(t, packet, "prepared", "state")
	expectAt(t, packet, true, "advisoryOnly")
	expectAt(t, packet, false, "authority", "mayApproveExceptions")
	expectAt(t, packet, false, "authority", "mayBlockChanges")
	expectAt(t, packet, base, "range", "base")
	expectAt(t, packet, head, "range", "head")
	expectAt(t, packet, ownChangedPath, "changedFiles", 0)
	if listLen(at(packet, "changedFiles")) != 1 {
		t.Errorf("want exactly the signin file changed\n%s", dump(packet))
	}
	expectAt(t, packet, ownReadmePath, "source", "apiSources", 0, "path")
	expectAt(t, packet, "not_started", "providerState", "status")
	expectAt(t, packet, 1.5, "limits", "maxCostUsd")
	if id, _ := at(packet, "requestId").(string); !regexp.MustCompile(`^[a-f0-9]{64}$`).MatchString(id) {
		t.Errorf("requestId %q is not a sha-256 hex digest", id)
	}
	if diff, _ := at(packet, "source", "diff", "content").(string); !strings.Contains(diff, "local_device_flow") {
		t.Errorf("the diff lacks the change\n%s", dump(packet))
	}
	if data, err := os.ReadFile(filepath.Join(dir, filepath.FromSlash(ownChangedPath))); err != nil || string(data) != ownAfter {
		t.Errorf("the worktree file changed: %v %q", err, data)
	}
}

func TestOwnershipPrepareWritesAFreshPacketFileOnly(t *testing.T) {
	dir, base, head := ownershipRepo(t, ownCatalog, ownReadme, ownBefore, ownAfter)
	out := filepath.Join(t.TempDir(), "packet.json")
	code, stdout, stderr := run(t, "ownership-review", "prepare", dir, "--base", base, "--head", head, "--out", out)
	if code != 0 || stdout != "" {
		t.Fatalf("exit %d, stdout %q, stderr %q", code, stdout, stderr)
	}
	written := readJSON(t, out)
	code, _, stderr = run(t, "ownership-review", "prepare", dir, "--base", base, "--head", head, "--out", out)
	if code != 1 || !strings.Contains(stderr, "EEXIST") {
		t.Fatalf("an existing packet was replaced: exit %d, stderr %q", code, stderr)
	}
	code, again := runJSON(t, "ownership-review", "prepare", dir, "--base", base, "--head", head)
	wantExit(t, code, 0, again)
	if at(again, "requestId") != at(written, "requestId") {
		t.Fatalf("the same range gave two request ids\n%s", dump(again))
	}
}

// The commits, the packet's hashes and the packet file's digest are the ones the
// Node implementation produced for the same repository (same content, identity
// and commit dates).
// They were made again after the catalog moved: Node's ownership-review.mjs (3f88968995^) with only its catalog path changed.
func TestOwnershipPacketIsByteIdenticalToTheNodeRun(t *testing.T) {
	t.Setenv("GIT_AUTHOR_DATE", "2020-01-02T03:04:05Z")
	t.Setenv("GIT_COMMITTER_DATE", "2020-01-02T03:04:05Z")
	catalog := `{"zeta":"<a>&\u2028\u0001","schema":1,"10":1e21,"2":1.50,"n":[1e-7,-0,100],"capabilities":[{"fingerprints":[{"id":"oauth.source.flow"}]}],"zeta":"<b>&` + "\u2028" + `"}`
	readme := "# OAuth <API> & \u2029 token=abcdefgh12345\n"
	after := "fn login() { <local> & \u2028 é 😀 \t\b\f " + "\xff\xfe\xe2\x82\x41\xed\xa0\x80" + " }\n"
	dir, base, head := ownershipRepo(t, catalog, readme, "fn login() { shared_oauth(); }\n", after)
	if base != "f87f4fbb594fb60406289368af2854d0de061dc0" || head != "860d51b6b6035d2f65ca73c68aef31cab94544d7" {
		t.Fatalf("fixture commits differ from the Node run: %s %s", base, head)
	}
	path := filepath.Join(t.TempDir(), "packet.json")
	if code, stdout, stderr := run(t, "ownership-review", "prepare", dir, "--base", base, "--head", head, "--out", path); code != 0 {
		t.Fatalf("exit %d, stdout %q, stderr %q", code, stdout, stderr)
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	// The catalog limit has been raised since the Node run; nothing else in the file may differ.
	nodeRun := strings.Replace(string(data), "491520", "98304", 1)
	if got := fmt.Sprintf("%x", sha256.Sum256([]byte(nodeRun))); got != "f558192509bd244102d6d4cd39c68c6164c1853ed6d83c26dd56ace4a1ed2aff" {
		t.Errorf("packet file digest %s", got)
	}
	expectAt(t, readJSON(t, path), "a4fbe912580e76b3942e56c43f94bfd09436c7ed8826435eb927d38235712bf7", "inputHash")
	expectAt(t, readJSON(t, path), "f0ae4f6144792d18d04511321e60f047769324b7272f08b746f878e790f66faa", "requestId")
}

func TestOwnershipPrepareRefusesBadRanges(t *testing.T) {
	dir, base, head := ownershipRepo(t, ownCatalog, ownReadme, ownBefore, ownAfter)
	cases := []struct {
		name    string
		args    []string
		exit    int
		message string
	}{
		{"no head", []string{"--base", base}, 2, "requires --base <commit> and --head <commit>"},
		{"a base that reads as an option", []string{"--base", "-x", "--head", head}, 1, "base and head must be commit refs"},
		{"a commit that does not exist", []string{"--base", strings.Repeat("0", 40), "--head", head}, 1, "git"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			code, _, stderr := run(t, append([]string{"ownership-review", "prepare", dir}, c.args...)...)
			if code != c.exit || !strings.Contains(stderr, c.message) {
				t.Fatalf("exit %d, want %d with %q; stderr %q", code, c.exit, c.message, stderr)
			}
		})
	}
}

func TestOwnershipPrepareAsksForASplitReviewOfAHugeRange(t *testing.T) {
	dir, base, head := ownershipRepo(t, ownCatalog, ownReadme, ownBefore, strings.Repeat("local_device_flow();\n", 10000))
	code, _, stderr := run(t, "ownership-review", "prepare", dir, "--base", base, "--head", head)
	if code != 1 || !strings.Contains(stderr, "split review") {
		t.Fatalf("exit %d, stderr %q", code, stderr)
	}
}

func TestOwnershipVerifyRejectsAPacketChangedAfterPrepare(t *testing.T) {
	dir, base, head := ownershipRepo(t, ownCatalog, ownReadme, ownBefore, ownAfter)
	packetPath, _ := preparePacket(t, dir, base, head)
	data, err := os.ReadFile(packetPath)
	if err != nil {
		t.Fatal(err)
	}
	tampered := bytes.ReplaceAll(data, []byte("local_device_flow"), []byte("altered_flow"))
	if bytes.Equal(tampered, data) {
		t.Fatal("the packet has nothing to alter")
	}
	if err := os.WriteFile(packetPath, tampered, 0o644); err != nil {
		t.Fatal(err)
	}
	receiptPath := filepath.Join(t.TempDir(), "receipt.json")
	putBytes(t, filepath.Dir(receiptPath), "receipt.json", []byte("{}"))
	code, _, stderr := run(t, "ownership-review", "verify", "--packet", packetPath, "--receipt", receiptPath)
	if code != 1 || !strings.Contains(stderr, "integrity failed") {
		t.Fatalf("exit %d, stderr %q", code, stderr)
	}
}

// No command produces a supervised receipt, so these journeys only refuse receipts:
// a receipt without supervision evidence is refused by name.
func TestOwnershipVerifyRefusesAReceiptWithoutItsEvidence(t *testing.T) {
	dir, base, head := ownershipRepo(t, ownCatalog, ownReadme, ownBefore, ownAfter)
	packetPath, packet := preparePacket(t, dir, base, head)
	requestID, inputHash := at(packet, "requestId"), at(packet, "inputHash")
	finding := object{"file": "outside.rs", "line": 3, "catalogRefs": []any{"made.up"}, "rationale": "Concern.", "confidence": 0.5}
	cases := []struct {
		name    string
		receipt object
		errors  []string
	}{
		{"identity only", object{"requestId": requestID, "inputHash": inputHash}, []string{"supervised session identity is unverified or unsupported", "transcript evidence is missing", "provider cost is missing or exceeds packet limit"}},
		{"another packet's request", object{"requestId": "0000", "inputHash": inputHash}, []string{"receipt request identity does not match packet"}},
		{"a finding outside the changed files", object{"requestId": requestID, "inputHash": inputHash, "usage": object{"costUsd": 0.12}, "review": object{"findings": []any{finding}}}, []string{"finding 0 lacks a valid changed location"}},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			receiptPath := filepath.Join(t.TempDir(), "receipt.json")
			putJSON(t, filepath.Dir(receiptPath), "receipt.json", c.receipt)
			code, report := runJSON(t, "ownership-review", "verify", "--packet", packetPath, "--receipt", receiptPath)
			wantExit(t, code, 2, report)
			expectAt(t, report, false, "valid")
			expectAt(t, report, "receipt_incomplete", "state")
			expectAt(t, report, true, "advisoryOnly")
			errs := dump(at(report, "errors"))
			for _, want := range c.errors {
				if !strings.Contains(errs, want) {
					t.Errorf("errors do not name %q\n%s", want, errs)
				}
			}
		})
	}
}

// ---- marketplace ----

// pulseRemote lists pulse for Claude from a public repository.
func pulseRemote() object {
	return object{"name": "pulse", "description": "Message AI chats on paired machines through Pulse chat.", "category": "productivity", "version": "0.1.0", "url": "https://github.com/Orthic-Labs/pulse.git", "ref": "main", "hosts": object{"claude": object{"path": "plugins/claude/pulse"}}}
}

// legionRemote lists legion for Claude from a public repository.
func legionRemote() object {
	return object{"name": "legion", "description": "Legion orchestrates capability selection and authority attachment for AI-assisted engineering.", "version": "0.3.23", "url": "https://github.com/Orthic-Labs/legion.git", "ref": "main", "hosts": object{"claude": object{"path": "."}}}
}

// pulseVendored lists pulse for Claude and Codex from the marketplace repository itself.
func pulseVendored() object {
	return object{"name": "pulse", "description": "Message AI chats on paired machines through Pulse chat.", "category": "productivity", "version": "0.1.0", "hosts": object{"claude": object{"local": "./plugins/claude/pulse"}, "codex": object{"local": "./plugins/codex/pulse"}}}
}

func sourceList(entries ...object) object {
	plugins := []any{}
	for _, entry := range entries {
		plugins = append(plugins, entry)
	}
	return object{"schemaVersion": 1, "name": "right-suite", "owner": object{"name": "Orthic Labs"}, "plugins": plugins}
}

func entryAt(list object, index int) object {
	return at(list, "plugins", index).(object)
}

// hostOf is the named host of a source-list entry.
func hostOf(list object, index int, host string) object {
	return entryAt(list, index)["hosts"].(object)[host].(object)
}

// writePulseClaude writes a Claude-native plugin into root.
func writePulseClaude(t *testing.T, root, name, version, description string) {
	t.Helper()
	putJSON(t, root, ".claude-plugin/plugin.json", object{"name": name, "version": version, "description": "Pulse Chat for Claude Code.", "author": object{"name": "Orthic Labs"}})
	putBytes(t, root, "skills/pulse-bridge/SKILL.md", []byte(skillText("pulse-bridge", description)))
}

// writePortable writes a portable plugin, with its skill folder, into root.
func writePortable(t *testing.T, root, name, version, description string) {
	t.Helper()
	putBytes(t, root, "plugin.json", manifestJSON(t, "$schema", portableSchema, "name", name, "version", version))
	putBytes(t, root, "skills/"+name+"/SKILL.md", []byte(skillText(name, description)))
}

// vendoredMarketplace is a marketplace repository that vendors pulse for Claude
// and Codex, lists them and then the given entries. It returns the parent
// folder, the repository root and the source list.
func vendoredMarketplace(t *testing.T, description string, entries ...object) (string, string, string) {
	t.Helper()
	parent := t.TempDir()
	root := filepath.Join(parent, "right-plugins")
	writePulseClaude(t, filepath.Join(root, "plugins", "claude", "pulse"), "pulse", "0.1.0", description)
	putJSON(t, root, "plugins/codex/pulse/.codex-plugin/plugin.json", object{"name": "pulse", "version": "0.1.0", "description": "Pulse Chat for Codex.", "skills": "./skills/"})
	putBytes(t, root, "plugins/codex/pulse/skills/pulse-bridge/SKILL.md", []byte(skillText("pulse-bridge", description)))
	putJSON(t, root, "marketplace/plugins.json", sourceList(append([]object{pulseVendored()}, entries...)...))
	return parent, root, filepath.Join(root, "marketplace", "plugins.json")
}

// pulseCheckout writes a Claude-native pulse checkout into a workspace of checkouts.
func pulseCheckout(t *testing.T, workspace, name, version, description string) {
	t.Helper()
	writePulseClaude(t, filepath.Join(workspace, "pulse", "plugins", "claude", "pulse"), name, version, description)
}

func TestMarketplaceBuildWritesTheClaudeManifestFromTheList(t *testing.T) {
	dir := t.TempDir()
	legion := legionRemote()
	legion["sha"] = strings.Repeat("a", 40)
	putJSON(t, dir, "marketplace/plugins.json", sourceList(pulseRemote(), legion))
	sources := filepath.Join(dir, "marketplace", "plugins.json")
	code, report := runJSON(t, "marketplace", "build", "--sources", sources, "--out", dir)
	wantExit(t, code, 0, report)
	expectAt(t, report, filepath.Join(dir, ".claude-plugin", "marketplace.json"), "written", 0)
	claude := readJSON(t, filepath.Join(dir, ".claude-plugin", "marketplace.json"))
	expectAt(t, claude, "https://github.com/Orthic-Labs/legion.git", "plugins", 1, "source", "url")
	expectAt(t, claude, strings.Repeat("a", 40), "plugins", 1, "source", "sha")
	mustNotExist(t, filepath.Join(dir, ".agents", "plugins", "marketplace.json"))
	code, report = runJSON(t, "marketplace", "build", "--sources", sources, "--out", dir, "--check")
	wantExit(t, code, 0, report)
	putBytes(t, dir, ".claude-plugin/marketplace.json", []byte("{}\n"))
	code, report = runJSON(t, "marketplace", "build", "--sources", sources, "--out", dir, "--check")
	wantExit(t, code, 1, report)
	expectAt(t, report, ".claude-plugin/marketplace.json", "drift", 0)
	code, report = runJSON(t, "marketplace", "build", "--sources", sources, "--out", t.TempDir(), "--check")
	wantExit(t, code, 1, report)
}

func TestMarketplaceBuildRefusesAnUnsafeSourceList(t *testing.T) {
	cases := []struct {
		name   string
		change func(list object)
	}{
		{"name not kebab-case", func(list object) { entryAt(list, 0)["name"] = "Pulse Chat" }},
		{"plain http URL", func(list object) { entryAt(list, 0)["url"] = "http://github.com/Orthic-Labs/pulse.git" }},
		{"scp-style URL", func(list object) { entryAt(list, 0)["url"] = "git@github.com:Orthic-Labs/pulse.git" }},
		{"file URL", func(list object) { entryAt(list, 0)["url"] = "file:///tmp/pulse" }},
		{"URL with a password", func(list object) {
			entryAt(list, 0)["url"] = "https://user:made-up-pass@github.com/Orthic-Labs/pulse.git"
		}},
		{"no ref", func(list object) { delete(entryAt(list, 0), "ref") }},
		{"ref with a space", func(list object) { entryAt(list, 0)["ref"] = "has space" }},
		{"sha too short", func(list object) { entryAt(list, 0)["sha"] = "abc123" }},
		{"version not semver", func(list object) { entryAt(list, 0)["version"] = "one" }},
		{"description too short", func(list object) { entryAt(list, 0)["description"] = "short" }},
		{"no hosts", func(list object) { entryAt(list, 0)["hosts"] = object{} }},
		{"unknown host", func(list object) { entryAt(list, 0)["hosts"] = object{"vim": object{"path": "."}} }},
		{"claude path climbs out", func(list object) { hostOf(list, 0, "claude")["path"] = "../escape" }},
		{"claude path absolute", func(list object) { hostOf(list, 0, "claude")["path"] = "/abs/path" }},
		{"claude path with a backslash", func(list object) { hostOf(list, 0, "claude")["path"] = `a\b` }},
		{"absolute local path on a remote host", func(list object) { hostOf(list, 0, "claude")["local"] = "/abs/plugin" }},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			dir := t.TempDir()
			list := sourceList(pulseRemote(), legionRemote())
			c.change(list)
			putJSON(t, dir, "marketplace/plugins.json", list)
			code, stdout, stderr := run(t, "marketplace", "build", "--sources", filepath.Join(dir, "marketplace", "plugins.json"), "--out", dir)
			output := stdout + stderr
			if code != 1 || !strings.Contains(output, "marketplace-sources") || strings.Contains(output, "made-up-pass") {
				t.Fatalf("exit %d, want 1 with a marketplace-sources finding and no password\n%s", code, output)
			}
			mustNotExist(t, filepath.Join(dir, ".claude-plugin", "marketplace.json"))
		})
	}
}

func TestMarketplaceBuildRefusesLocalPathsOutsideTheRepository(t *testing.T) {
	values := []string{"/abs/plugin", "./../escape", "./a/../b", "plugins/pulse", `.\plugins`, "./", "C:/plugins/pulse", "//server/share", "./a//b"}
	for _, host := range []string{"claude", "codex"} {
		for _, value := range values {
			t.Run(host+" "+value, func(t *testing.T) {
				list := sourceList(pulseVendored())
				hostOf(list, 0, host)["local"] = value
				dir := t.TempDir()
				putJSON(t, dir, "marketplace/plugins.json", list)
				code, stdout, stderr := run(t, "marketplace", "build", "--sources", filepath.Join(dir, "marketplace", "plugins.json"), "--out", dir)
				claim := "hosts." + host + ".local must be a ./relative path inside the marketplace repository"
				if code != 1 || !strings.Contains(stdout+stderr, claim) {
					t.Fatalf("exit %d, want 1 with %q\n%s%s", code, claim, stdout, stderr)
				}
			})
		}
	}
}

func TestMarketplaceValidateChecksVendoredPluginsAndTheirManifests(t *testing.T) {
	parent, root, sources := vendoredMarketplace(t, pulseDescription, legionRemote())
	code, report := runJSON(t, "marketplace", "build", "--sources", sources, "--out", root)
	wantExit(t, code, 0, report)
	writePortable(t, filepath.Join(parent, "legion"), "legion", "0.3.23", scrapeDescription)
	code, report = runJSON(t, "marketplace", "validate", "--sources", sources, "--out", root, "--workspace", root)
	wantExit(t, code, 0, report)
	if listLen(at(report, "plugins")) != 3 {
		t.Fatalf("want pulse for claude and codex, and legion for claude\n%s", dump(report))
	}
	if source := fmt.Sprint(at(report, "plugins", 0, "source")); !strings.HasPrefix(source, "local ./plugins/claude/pulse in marketplace repository ") {
		t.Errorf("pulse source %q", source)
	}
	if source := fmt.Sprint(at(report, "plugins", 2, "source")); !strings.Contains(source, "workspace checkout") || !strings.Contains(source, "legion") {
		t.Errorf("legion source %q", source)
	}
	putBytes(t, root, ".claude-plugin/marketplace.json", []byte("{}\n"))
	code, report = runJSON(t, "marketplace", "validate", "--sources", sources, "--out", root, "--workspace", root)
	wantExit(t, code, 1, report)
	if ruleFinding(at(report, "findings"), "marketplace-drift") == nil {
		t.Fatalf("a stale manifest is not drift\n%s", dump(report))
	}
}

func TestMarketplaceValidateResolvesPluginsInAWorkspace(t *testing.T) {
	dir := t.TempDir()
	sources := filepath.Join(dir, "marketplace", "plugins.json")
	putJSON(t, dir, "marketplace/plugins.json", sourceList(pulseRemote()))
	ws := t.TempDir()
	pulseCheckout(t, ws, "pulse", "0.1.0", pulseDescription)
	code, report := runJSON(t, "marketplace", "validate", "--sources", sources, "--workspace", ws, "--no-drift")
	wantExit(t, code, 0, report)
	if source := fmt.Sprint(at(report, "plugins", 0, "source")); !strings.Contains(source, "workspace checkout") {
		t.Fatalf("source %q", source)
	}
	cases := []struct {
		name        string
		plugin      string
		version     string
		description string
		noCheckout  bool
		ruleID      string
	}{
		{"renamed plugin", "pulse-bridge", "0.1.0", pulseDescription, false, "marketplace-plugin-name"},
		{"bumped version", "pulse", "0.2.0", pulseDescription, false, "marketplace-plugin-version"},
		{"vague skill description", "pulse", "0.1.0", "A chat tool.", false, "skill-description-length"},
		{"no checkout in the workspace", "", "", "", true, "marketplace-plugin-unresolved"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			ws := t.TempDir()
			if !c.noCheckout {
				pulseCheckout(t, ws, c.plugin, c.version, c.description)
			}
			code, report := runJSON(t, "marketplace", "validate", "--sources", sources, "--workspace", ws, "--no-drift")
			wantExit(t, code, 1, report)
			wantRule(t, at(report, "plugins", 0, "findings"), c.ruleID, "error", "")
		})
	}
	t.Run("no workspace and no fetch", func(t *testing.T) {
		code, report := runJSON(t, "marketplace", "validate", "--sources", sources, "--no-drift")
		wantExit(t, code, 1, report)
		wantRule(t, at(report, "plugins", 0, "findings"), "marketplace-plugin-unresolved", "error", "--workspace")
	})
}

func TestMarketplaceValidateCountsAKnownIssueAsWaivedNotClean(t *testing.T) {
	dir := t.TempDir()
	sources := filepath.Join(dir, "marketplace", "plugins.json")
	entry := pulseRemote()
	entry["knownIssues"] = "the pulse chat owns this description and is fixing it"
	putJSON(t, dir, "marketplace/plugins.json", sourceList(entry))
	ws := t.TempDir()
	pulseCheckout(t, ws, "pulse", "0.1.0", "A chat tool.")
	code, report := runJSON(t, "marketplace", "validate", "--sources", sources, "--workspace", ws, "--no-drift")
	wantExit(t, code, 0, report)
	if n, _ := at(report, "plugins", 0, "waived", "errors").(float64); n < 1 {
		t.Fatalf("the waiver does not count the errors\n%s", dump(report))
	}
	wantRule(t, at(report, "plugins", 0, "findings"), "skill-description-length", "error", "")
	wantRule(t, at(report, "findings"), "marketplace-waived", "warning", "the pulse chat owns this description")
	if claim := fmt.Sprint(ruleFinding(at(report, "findings"), "marketplace-waived")["claim"]); !strings.HasPrefix(claim, "pulse/claude: ") {
		t.Fatalf("the waiver does not name the plugin and host: %s", claim)
	}
	other := t.TempDir()
	pulseCheckout(t, other, "other", "0.1.0", "A chat tool.")
	code, report = runJSON(t, "marketplace", "validate", "--sources", sources, "--workspace", other, "--no-drift")
	wantExit(t, code, 1, report)
	if at(report, "plugins", 0, "waived") != nil {
		t.Fatalf("an identity error was waived\n%s", dump(report))
	}
}

func TestMarketplaceValidateDetectsAStaleManifestUntilBuilt(t *testing.T) {
	dir := t.TempDir()
	sources := filepath.Join(dir, "marketplace", "plugins.json")
	putJSON(t, dir, "marketplace/plugins.json", sourceList(pulseRemote()))
	ws := t.TempDir()
	pulseCheckout(t, ws, "pulse", "0.1.0", pulseDescription)
	out := filepath.Join(t.TempDir(), "out")
	code, report := runJSON(t, "marketplace", "validate", "--sources", sources, "--out", out, "--workspace", ws)
	wantExit(t, code, 1, report)
	if ruleFinding(at(report, "findings"), "marketplace-drift") == nil {
		t.Fatalf("no manifest on disk is not drift\n%s", dump(report))
	}
	code, report = runJSON(t, "marketplace", "build", "--sources", sources, "--out", out)
	wantExit(t, code, 0, report)
	code, report = runJSON(t, "marketplace", "validate", "--sources", sources, "--out", out, "--workspace", ws)
	wantExit(t, code, 0, report)
}

func TestMarketplaceValidateRefusesLocalPluginsThatDoNotResolve(t *testing.T) {
	t.Run("path not in the repository", func(t *testing.T) {
		_, root, sources := vendoredMarketplace(t, pulseDescription)
		list := sourceList(pulseVendored())
		hostOf(list, 0, "claude")["local"] = "./plugins/nowhere"
		putJSON(t, root, "marketplace/plugins.json", list)
		code, report := runJSON(t, "marketplace", "validate", "--sources", sources, "--out", root, "--no-drift")
		wantExit(t, code, 1, report)
		wantRule(t, at(report, "plugins", 0, "findings"), "marketplace-plugin-unresolved", "error", "local path ./plugins/nowhere does not exist in the marketplace repository")
	})
	t.Run("symlink leaves the repository", func(t *testing.T) {
		parent, root, sources := vendoredMarketplace(t, pulseDescription)
		writePulseClaude(t, filepath.Join(parent, "outside-plugin"), "pulse", "0.1.0", pulseDescription)
		makeLink(t, filepath.Join(parent, "outside-plugin"), filepath.Join(root, "plugins", "linked"))
		list := sourceList(pulseVendored())
		hostOf(list, 0, "claude")["local"] = "./plugins/linked"
		putJSON(t, root, "marketplace/plugins.json", list)
		code, report := runJSON(t, "marketplace", "validate", "--sources", sources, "--out", root, "--no-drift")
		wantExit(t, code, 1, report)
		wantRule(t, at(report, "plugins", 0, "findings"), "marketplace-plugin-unresolved", "error", "escapes the marketplace repository")
	})
	t.Run("version differs from the plugin", func(t *testing.T) {
		_, root, sources := vendoredMarketplace(t, pulseDescription)
		list := sourceList(pulseVendored())
		entryAt(list, 0)["version"] = "9.9.9"
		putJSON(t, root, "marketplace/plugins.json", list)
		code, report := runJSON(t, "marketplace", "validate", "--sources", sources, "--out", root, "--no-drift")
		wantExit(t, code, 1, report)
		wantRule(t, at(report, "plugins", 0, "findings"), "marketplace-plugin-version", "error", "")
	})
	t.Run("vague skill description", func(t *testing.T) {
		_, root, sources := vendoredMarketplace(t, "A chat tool.")
		code, report := runJSON(t, "marketplace", "validate", "--sources", sources, "--out", root, "--no-drift")
		wantExit(t, code, 1, report)
		wantRule(t, at(report, "plugins", 0, "findings"), "skill-description-length", "error", "")
	})
}

func TestMarketplaceValidateResolvesLocalPluginsOnlyAgainstARoot(t *testing.T) {
	_, root, sources := vendoredMarketplace(t, pulseDescription)
	code, report := runJSON(t, "marketplace", "validate", "--sources", sources, "--out", root, "--no-drift")
	wantExit(t, code, 0, report)
	code, report = runJSON(t, "marketplace", "validate", "--sources", sources, "--workspace", root, "--no-drift")
	wantExit(t, code, 0, report)
	// --out defaults to the current folder, so with no --out a folder with no plugins cannot resolve them.
	t.Chdir(t.TempDir())
	code, report = runJSON(t, "marketplace", "validate", "--sources", sources, "--no-drift")
	wantExit(t, code, 1, report)
	wantRule(t, at(report, "plugins", 0, "findings"), "marketplace-plugin-unresolved", "error", "does not exist in the marketplace repository")
}

// Fetch clones only https repositories, so a local repository is refused and a
// repository that cannot be reached is reported as unresolved. A successful
// clone needs a public repository and is not journeyed offline.
func TestMarketplaceFetchRefusesALocalRepositoryURL(t *testing.T) {
	isolateGit(t)
	repo := t.TempDir()
	putBytes(t, repo, "plugin.json", manifestJSON(t, "$schema", portableSchema, "name", "pulse", "version", "0.1.0"))
	gitIn(t, repo, "init", "-q", "-b", "main")
	gitIn(t, repo, "add", ".")
	gitIn(t, repo, "commit", "-qm", "plugin")
	slashed := filepath.ToSlash(repo)
	if !strings.HasPrefix(slashed, "/") {
		slashed = "/" + slashed
	}
	entry := pulseRemote()
	entry["url"] = "file://" + slashed
	dir := t.TempDir()
	putJSON(t, dir, "marketplace/plugins.json", sourceList(entry))
	code, report := runJSON(t, "marketplace", "validate", "--sources", filepath.Join(dir, "marketplace", "plugins.json"), "--fetch", "--no-drift")
	wantExit(t, code, 1, report)
	if !strings.Contains(dump(report), "must be a public https git URL") {
		t.Fatalf("a local repository was not refused by name\n%s", dump(report))
	}
}

func TestMarketplaceFetchReportsAnUnreachableRepository(t *testing.T) {
	entry := pulseRemote()
	entry["url"] = "https://fetch-check.invalid/orthic/pulse.git"
	dir := t.TempDir()
	putJSON(t, dir, "marketplace/plugins.json", sourceList(entry))
	code, report := runJSON(t, "marketplace", "validate", "--sources", filepath.Join(dir, "marketplace", "plugins.json"), "--fetch", "--no-drift")
	wantExit(t, code, 1, report)
	wantRule(t, at(report, "plugins", 0, "findings"), "marketplace-plugin-unresolved", "error", "pulse/claude")
}
