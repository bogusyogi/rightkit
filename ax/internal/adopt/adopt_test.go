package adopt

import (
	"encoding/json"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"testing"
)

func mkdir(t *testing.T, root, relPath string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Join(root, filepath.FromSlash(relPath)), 0o755); err != nil {
		t.Fatal(err)
	}
}

func put(t *testing.T, root, relPath, content string) {
	t.Helper()
	target := filepath.Join(root, filepath.FromSlash(relPath))
	mkdir(t, root, filepath.ToSlash(filepath.Dir(filepath.FromSlash(relPath))))
	if err := os.WriteFile(target, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}

func requireArgs(t *testing.T, result Result, want ...string) {
	t.Helper()
	surface := result.Manifest.Surfaces.MCP
	if surface == nil {
		t.Fatalf("no serve command: %+v", result.Findings)
	}
	if surface.Command != "node" || surface.Cwd != "${ARTIFACT_ROOT}" || !slices.Equal(surface.Args, want) {
		t.Fatalf("serve %+v, want args %q", surface, want)
	}
}

func TestInfersEachScenariosDir(t *testing.T) {
	for _, dir := range []string{"evals/ax/scenarios", "ax/scenarios", "test/ax/scenarios"} {
		repo := t.TempDir()
		mkdir(t, repo, dir)
		if got := Repo(repo, Options{DryRun: true}).Manifest.AX.ScenariosDir; got != dir {
			t.Errorf("got %q, want %q", got, dir)
		}
	}
}

func TestInfersServeFromBin(t *testing.T) {
	repo := t.TempDir()
	put(t, repo, "package.json", `{"name":"@acme/tool","bin":{"z":"./bin/../cli.js","a":"other.js"}}`)
	requireArgs(t, Repo(repo, Options{DryRun: true}), "${ARTIFACT_ROOT}/cli.js")
}

func TestServeHintWinsOverBin(t *testing.T) {
	repo := t.TempDir()
	put(t, repo, "package.json", `{"bin":{"a":"other.js"}}`)
	put(t, repo, "scripts/cortex-mcp.mjs", "")
	requireArgs(t, Repo(repo, Options{DryRun: true}), "${ARTIFACT_ROOT}/scripts/cortex-mcp.mjs")
}

func TestRewritesPathLikeServeArgs(t *testing.T) {
	repo := t.TempDir()
	mkdir(t, repo, "evals/ax/scenarios")
	result := Repo(repo, Options{DryRun: true, Serve: &Serve{Command: "node", Args: []string{"scripts/{server}.mjs", "--stdio", `.\dir\`}}})
	requireArgs(t, result, "${ARTIFACT_ROOT}/scripts/{server}.mjs", "--stdio", "${ARTIFACT_ROOT}/dir/")
	if !result.Ok {
		t.Fatalf("%+v", result.Findings)
	}
}

func TestRefusesAbsoluteServeArg(t *testing.T) {
	for _, arg := range []string{"/usr/bin/server.mjs", `\\host\share`, `C:\server.mjs`, "../outside.mjs", "dist/../../outside.mjs", ".."} {
		repo := t.TempDir()
		mkdir(t, repo, "ax/scenarios")
		result := Repo(repo, Options{DryRun: true, Serve: &Serve{Command: "node", Args: []string{arg}}})
		if result.Ok || result.Manifest.Surfaces.MCP != nil || len(result.Findings) != 1 || result.Findings[0].Code != "unsafe_serve_arg" {
			t.Errorf("%s: %+v", arg, result)
		}
	}
}

func TestStringBinIsTheProgram(t *testing.T) {
	repo := t.TempDir()
	mkdir(t, repo, "ax/scenarios")
	put(t, repo, "package.json", `{"bin":"dist/server.js"}`)
	result := Repo(repo, Options{DryRun: true})
	if surface := result.Manifest.Surfaces.MCP; surface == nil || len(surface.Args) != 1 || surface.Args[0] != "${ARTIFACT_ROOT}/dist/server.js" {
		t.Fatalf("%+v", result.Manifest.Surfaces.MCP)
	}
}

func TestDryRunWritesNothing(t *testing.T) {
	repo := t.TempDir()
	result := Repo(repo, Options{DryRun: true})
	if _, err := os.Stat(filepath.Join(repo, ".rightax.json")); !errors.Is(err, fs.ErrNotExist) {
		t.Fatalf("manifest written on dry run: %v", err)
	}
	data, err := json.Marshal(result.Written)
	if err != nil || string(data) != "[]" {
		t.Fatalf("written marshals as %s: %v", data, err)
	}
	if result.Ok || len(result.Findings) != 2 || result.Findings[0].Code != "no_scenarios_dir" || result.Findings[1].Code != "no_serve_command" {
		t.Fatalf("%+v", result.Findings)
	}
}

// The expected bytes are the Node output with schemaVersion 2 changed to 3.
func TestWritesNodeBytes(t *testing.T) {
	repo := t.TempDir()
	mkdir(t, repo, "ax/scenarios")
	put(t, repo, "package.json", `{"name":"@acme/<tool>","bin":{"z":"./bin/../cli.js","a":"other.js"}}`)
	result := Repo(repo, Options{})
	if !result.Ok || !slices.Equal(result.Written, []string{".rightax.json"}) {
		t.Fatalf("%+v", result)
	}
	data, err := os.ReadFile(filepath.Join(repo, ".rightax.json"))
	if err != nil {
		t.Fatal(err)
	}
	want := "{\n  \"schemaVersion\": 3,\n  \"surfaces\": {\n    \"mcp\": {\n      \"command\": \"node\",\n      \"args\": [\n        \"${ARTIFACT_ROOT}/cli.js\"\n      ],\n      \"cwd\": \"${ARTIFACT_ROOT}\"\n    }\n  },\n  \"plugin\": {\n    \"name\": \"<tool>\"\n  },\n  \"ax\": {\n    \"scenariosDir\": \"ax/scenarios\",\n    \"gates\": {\n      \"static\": \"report-only\",\n      \"conformance\": \"report-only\",\n      \"behavioral\": \"report-only\",\n      \"adversarial\": \"report-only\"\n    },\n    \"claimBoundaryRequired\": false\n  }\n}\n"
	if string(data) != want {
		t.Fatalf("got:\n%s", data)
	}
}
