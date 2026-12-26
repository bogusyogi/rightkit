//go:build windows

package owner

import (
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
)

const (
	testRole = "RIGHTKIT_QA_TEST_ROLE"
	testDir  = "RIGHTKIT_QA_TEST_DIR"
)

// TestMain lets this test program also be the runner and the app of the test below.
func TestMain(m *testing.M) {
	switch os.Getenv(testRole) {
	case "app":
		time.Sleep(time.Minute)
		os.Exit(0)
	case "runner":
		runAndCrash(os.Getenv(testDir))
	}
	os.Exit(m.Run())
}

// runAndCrash starts the app, prints its pid and ends without stopping it.
func runAndCrash(dir string) {
	self, err := os.Executable()
	if err != nil {
		os.Stderr.WriteString(err.Error())
		os.Exit(1)
	}
	spec := NewOwnerLaunch("demo", self, dir)
	spec.DieWithRunner = true
	spec.Env = []EnvPair{{testRole, "app"}}
	ch, err := spawnProcess(spec, filepath.Join(dir, "token"), filepath.Join(dir, "app.log"), time.Now().Add(time.Minute), nil)
	if err != nil {
		os.Stderr.WriteString(err.Error())
		os.Exit(1)
	}
	os.Stdout.WriteString(itoa(ch.pid))
	os.Exit(0)
}

func TestAnAppTiedToTheRunnerDiesWhenTheRunnerDies(t *testing.T) {
	self, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	runner := exec.Command(self)
	runner.Env = append(os.Environ(), testRole+"=runner", testDir+"="+t.TempDir())
	out, err := runner.Output()
	if err != nil {
		t.Fatalf("the runner failed: %v", err)
	}
	parsed, err := strconv.ParseUint(strings.TrimSpace(string(out)), 10, 32)
	if err != nil {
		t.Fatalf("the runner gave no pid: %q", out)
	}
	pid := uint32(parsed)
	t.Cleanup(func() { killTree(pid) })
	deadline := time.Now().Add(10 * time.Second)
	for processAlive(pid) && time.Now().Before(deadline) {
		time.Sleep(50 * time.Millisecond)
	}
	if processAlive(pid) {
		t.Fatalf("the app (pid %d) outlived its runner", pid)
	}
}
