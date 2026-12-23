package owner

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

const sleeperEnv = "OWNER_TEST_SLEEPER"

// TestSleeper is the process that the quit test ends. It does nothing in a normal run.
func TestSleeper(t *testing.T) {
	if os.Getenv(sleeperEnv) == "" {
		return
	}
	time.Sleep(time.Minute)
}

// stuckTokenFile is a path that os.Remove refuses on every system: a folder with a file in it.
func stuckTokenFile(t *testing.T) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "token")
	if err := os.MkdirAll(filepath.Join(path, "held"), 0o700); err != nil {
		t.Fatal(err)
	}
	return path
}

func startedApp(t *testing.T, tokenFile string) *App {
	t.Helper()
	cmd := exec.Command(os.Args[0], "-test.run=^TestSleeper$")
	cmd.Env = append(os.Environ(), sleeperEnv+"=1")
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	done := make(chan struct{})
	go func() { _ = cmd.Wait(); close(done) }()
	t.Cleanup(func() { _ = cmd.Process.Kill(); <-done })
	pid := uint32(cmd.Process.Pid)
	owner := &OwnerApp{}
	owner.endpoint.Store("")
	return &App{
		OwnerApp:  owner,
		child:     &child{cmd: cmd, pid: pid, done: done},
		pid:       pid,
		tokenFile: tokenFile,
		ownsToken: true,
		tracker:   NewTracker(),
	}
}

func TestQuitNamesATokenFileThatStays(t *testing.T) {
	path := stuckTokenFile(t)
	report, err := startedApp(t, path).Quit()
	if err == nil || !strings.Contains(err.Error(), path) {
		t.Fatalf("a token file that stays must end in an error with its path, got %v", err)
	}
	if !report.ProcessGone {
		t.Fatal("the process must be ended even when the token file stays")
	}
}

func TestQuitRemovesTheTokenFile(t *testing.T) {
	path := filepath.Join(t.TempDir(), "token")
	if err := os.WriteFile(path, []byte("x"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := startedApp(t, path).Quit(); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("the token file is still there: %v", err)
	}
}

func TestAMissingTokenFileIsNoError(t *testing.T) {
	if err := removeTokenFile(filepath.Join(t.TempDir(), "gone")); err != nil {
		t.Fatal(err)
	}
}
