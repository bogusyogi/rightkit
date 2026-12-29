package owner

import (
	"os"
	"path/filepath"
	"testing"
	"time"
)

// armForDeadRun arms a snapshot of one folder as a process that is gone afterwards.
func armForDeadRun(t *testing.T) (env snapEnv, managed, live, marker string) {
	t.Helper()
	root := t.TempDir()
	if resolved, err := filepath.EvalSymlinks(root); err == nil {
		root = resolved
	}
	managed, live = filepath.Join(root, "managed"), filepath.Join(root, "data")
	if err := os.MkdirAll(live, 0o700); err != nil {
		t.Fatal(err)
	}
	writeNote(t, live, "before")
	env = defaultSnapEnv()
	env.pid = 4_000_000_000
	env.alive = func(uint32) bool { return false }
	env.running = func([]string) ([]string, error) { return nil, nil }
	env.quietWait, env.stoppedWait, env.poll = 0, 0, time.Millisecond
	armed, err := armSnapshot(env, "sample", SnapshotConfig{ExtraPaths: []string{live}, ProcessNames: []string{"sample"}}, managed)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { unregisterArmedMarker(armed.MarkerPath()) })
	env.pid = uint32(os.Getpid())
	return env, managed, live, armed.MarkerPath()
}

func writeNote(t *testing.T, dir, text string) {
	t.Helper()
	if err := os.WriteFile(filepath.Join(dir, "note.txt"), []byte(text), 0o600); err != nil {
		t.Fatal(err)
	}
}

func readNote(t *testing.T, dir string) string {
	t.Helper()
	b, err := os.ReadFile(filepath.Join(dir, "note.txt"))
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

func recoverGone(t *testing.T, env snapEnv, managed, marker string) {
	t.Helper()
	if _, err := recoverSnapAll(env, managed); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(marker); !os.IsNotExist(err) {
		t.Fatalf("the marker is still there: %v", err)
	}
}

func TestRecoveryKeepsLiveDataWhenTheRunNeverStarted(t *testing.T) {
	env, managed, live, marker := armForDeadRun(t)
	writeNote(t, live, "the owner's later work")
	recoverGone(t, env, managed, marker)
	if got := readNote(t, live); got != "the owner's later work" {
		t.Fatalf("live data is %q", got)
	}
	kept, err := filepath.Glob(filepath.Join(managed, setAsideDirName, "sample-*", rootsDirName, "0"))
	if err != nil || len(kept) != 1 {
		t.Fatalf("the copy was not kept: %v %v", kept, err)
	}
	if got := readNote(t, kept[0]); got != "before" {
		t.Fatalf("the kept copy is %q", got)
	}
}

func TestRecoveryRestoresWhatAStartedRunChanged(t *testing.T) {
	env, managed, live, marker := armForDeadRun(t)
	if err := snapMarkStarted(); err != nil {
		t.Fatal(err)
	}
	writeNote(t, live, "the journey's change")
	recoverGone(t, env, managed, marker)
	if got := readNote(t, live); got != "before" {
		t.Fatalf("live data is %q", got)
	}
}
