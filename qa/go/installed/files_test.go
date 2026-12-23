//go:build windows || linux || darwin

package installed

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"testing"
)

func TestSnapshotDifference(t *testing.T) {
	root := t.TempDir()
	put(t, filepath.Join(root, "keep"), "same")
	put(t, filepath.Join(root, "edit"), "one")
	put(t, filepath.Join(root, "drop"), "x")
	before, err := SnapshotTree(root, SnapshotOptions{})
	if err != nil {
		t.Fatal(err)
	}
	if diff := SnapshotDiff(before, before); len(diff) != 0 {
		t.Fatal(diff)
	}
	put(t, filepath.Join(root, "edit"), "two")
	put(t, filepath.Join(root, "dir", "new"), "y")
	if err := os.Remove(filepath.Join(root, "drop")); err != nil {
		t.Fatal(err)
	}
	after, err := SnapshotTree(root, SnapshotOptions{})
	if err != nil {
		t.Fatal(err)
	}
	want := []string{"added dir", "added dir/new", "changed edit", "removed drop"}
	if got := SnapshotDiff(before, after); !slices.Equal(got, want) {
		t.Fatalf("got %q", got)
	}
	if _, err := SnapshotTree(root, SnapshotOptions{MaxEntries: 2}); err == nil {
		t.Fatal("the entry bound did not hold")
	}
	gone, err := SnapshotTree(filepath.Join(root, "absent"), SnapshotOptions{})
	if err != nil || gone.Exists || len(SnapshotDiff(before, gone)) == 0 {
		t.Fatal(gone, err)
	}
	if _, err := SnapshotGuards(nil); err == nil {
		t.Fatal("no guards was accepted")
	}
}

func TestSnapshotLockedFile(t *testing.T) {
	root := t.TempDir()
	put(t, filepath.Join(root, "lock"), "")
	locked := func(string) (string, error) { return "", syscall.Errno(32) }
	got, err := SnapshotTree(root, SnapshotOptions{GOOS: "windows", hash: locked})
	if err != nil || !got.Entries["lock"].Locked {
		t.Fatal(got, err)
	}
	if _, err := SnapshotTree(root, SnapshotOptions{GOOS: "linux", hash: locked}); err == nil {
		t.Fatal("locked was accepted off Windows")
	}
	put(t, filepath.Join(root, "lock"), "data")
	if _, err := SnapshotTree(root, SnapshotOptions{GOOS: "windows", hash: locked}); err == nil {
		t.Fatal("a locked file with content was accepted")
	}
}

func TestArtifactEvidence(t *testing.T) {
	root := t.TempDir()
	if _, err := ArtifactEvidence(root, "out"); err == nil {
		t.Fatal("an empty folder was accepted")
	}
	put(t, filepath.Join(root, "a", "b"), "text")
	got, err := ArtifactEvidence(root, "out")
	if err != nil || len(got.Files) != 1 || got.Files[0].SHA256 != digest("text") {
		t.Fatal(got, err)
	}
	empty := put(t, filepath.Join(root, "empty"), "")
	for _, path := range []string{root, empty, filepath.Join(root, "absent")} {
		if _, err := ArtifactEvidence(path, "out"); err == nil {
			t.Fatalf("%s was accepted", path)
		}
	}
}

func TestStageAppCopy(t *testing.T) {
	root := t.TempDir()
	runtimeDir := filepath.Join(root, "runtime")
	put(t, filepath.Join(runtimeDir, "tool"), "installed")
	put(t, filepath.Join(runtimeDir, "lib"), "lib")
	options := StageOptions{
		GOOS:                "darwin",
		Out:                 filepath.Join(root, "out"),
		InstalledRuntimeDir: runtimeDir,
		EngineSource:        put(t, filepath.Join(root, "engine"), "engine"),
		EngineName:          "engine",
		Candidates:          []Candidate{{As: "tool", Path: put(t, filepath.Join(root, "candidate"), "candidate")}},
	}
	stage, err := StageAppCopy(options)
	if err != nil {
		t.Fatal(err)
	}
	for _, pair := range [][2]string{
		{stage.Engine, "engine"},
		{filepath.Join(stage.Runtime, "tool"), "candidate"},
		{filepath.Join(stage.Runtime, "lib"), "lib"},
		{filepath.Join(runtimeDir, "tool"), "installed"},
	} {
		if got, err := os.ReadFile(pair[0]); err != nil || string(got) != pair[1] {
			t.Fatal(pair[0], string(got), err)
		}
	}
	if _, err := StageAppCopy(options); err == nil {
		t.Fatal("a used stage was accepted")
	}
}

func TestStageRefusesAChangedCandidate(t *testing.T) {
	root := t.TempDir()
	runtimeDir := filepath.Join(root, "runtime")
	put(t, filepath.Join(runtimeDir, "tool"), "installed")
	_, err := StageAppCopy(StageOptions{
		GOOS:                "darwin",
		Out:                 filepath.Join(root, "out"),
		InstalledRuntimeDir: runtimeDir,
		EngineSource:        put(t, filepath.Join(root, "engine"), "engine"),
		EngineName:          "engine",
		Candidates: []Candidate{{
			As:     "tool",
			Path:   put(t, filepath.Join(root, "candidate"), "changed since it was read"),
			SHA256: digest("candidate"),
		}},
	})
	if err == nil || !strings.Contains(err.Error(), "digest mismatch") {
		t.Fatal(err)
	}
}

func TestCandidateTools(t *testing.T) {
	dir := t.TempDir()
	table := map[string]string{"up": "down"}
	if _, err := ReadCandidateTools(dir, table, "c"); err == nil {
		t.Fatal("an empty folder was accepted")
	}
	put(t, filepath.Join(dir, "up"), "x")
	got, err := ReadCandidateTools(dir, table, "c")
	if err != nil || len(got) != 1 || got[0].As != "down" {
		t.Fatal(got, err)
	}
	put(t, filepath.Join(dir, "stray"), "x")
	if _, err := ReadCandidateTools(dir, table, "c"); err == nil || !strings.Contains(err.Error(), "stray") {
		t.Fatal(err)
	}
}

func TestQuarantineAnswer(t *testing.T) {
	if marked, err := quarantineAnswer(toolResult{}); !marked || err != nil {
		t.Fatal(marked, err)
	}
	if marked, err := quarantineAnswer(toolResult{code: 1, output: "xattr: f: No such xattr: com.apple.quarantine"}); marked || err != nil {
		t.Fatal(marked, err)
	}
	if _, err := quarantineAnswer(toolResult{code: 1, output: "xattr: f: No such file or directory"}); err == nil {
		t.Fatal("a failed check read as clean")
	}
}

func TestProbeFailure(t *testing.T) {
	for _, err := range []error{syscall.ECONNREFUSED, context.DeadlineExceeded} {
		if probeFailure(err).Reachable {
			t.Fatal(err)
		}
	}
	if !probeFailure(errors.New("x509: certificate has expired")).Reachable {
		t.Fatal("a certificate fault read as unreachable")
	}
}
