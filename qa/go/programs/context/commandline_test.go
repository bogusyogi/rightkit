//go:build windows || linux || darwin

// The process contract hosts depend on: exit codes and the stdout/stderr split, answered locally
// with no resident.
package context_test

import (
	"strings"
	"testing"
)

func TestVersionAndHelpSucceedOnStdout(t *testing.T) {
	home := t.TempDir()
	version := run(t, home, "--version")
	if version.code != exitOK || !strings.HasPrefix(strings.TrimSpace(version.stdout), "membrane ") {
		t.Fatal(version)
	}
	help := run(t, home, "--help")
	if help.code != exitOK {
		t.Fatal(help)
	}
	for _, command := range []string{"context", "memory", "blueprint", "status", "hook", "serve", "init"} {
		if !strings.Contains(help.stdout, command) {
			t.Errorf("%s missing from help: %s", command, help.stdout)
		}
	}
}

func TestRemovedCommandsAreUsageErrors(t *testing.T) {
	home := t.TempDir()
	for _, command := range []string{"install", "uninstall", "activate", "update", "stdio-mcp", "cli"} {
		out := run(t, home, command)
		if out.code != exitUserError {
			t.Errorf("%s: %s", command, out)
		}
		if out.stdout != "" {
			t.Errorf("%s: usage errors never write stdout: %s", command, out)
		}
	}
}

func TestServeRejectsTheOldParentArguments(t *testing.T) {
	out := run(t, t.TempDir(), "serve", "--parent-pid", "1")
	if out.code != exitUserError {
		t.Fatal(out)
	}
}

func TestStatusJSONReportsAnAbsentResident(t *testing.T) {
	out := run(t, t.TempDir(), "status", "--json")
	if out.code != exitOK {
		t.Fatal(out)
	}
	status := object(t, out.stdout, out)
	// Without the resident section, "not running" would hold for any answer.
	if _, ok := status["resident"].(map[string]any); !ok {
		t.Fatalf("status reports no resident section: %s", out)
	}
	if at(status, "resident", "running") == true {
		t.Fatalf("a resident is reported running: %s", out)
	}
}

func TestABadHookCommandLineStillExitsZero(t *testing.T) {
	out := run(t, t.TempDir(), "hook", "--wire", "nowhere")
	if out.code != exitOK || out.stdout != "" {
		t.Fatal(out)
	}
}
