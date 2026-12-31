//go:build unix

package dogfood

import (
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

// An engine that starts and prints no startup line must not outlive the count.
func TestCountOpenAPIKillsAnEngineThatPrintsNoStartupLine(t *testing.T) {
	dir := t.TempDir()
	pidFile := filepath.Join(dir, "engine.pid")
	engine := filepath.Join(dir, "engine")
	script := "#!/bin/sh\n" +
		"case \"$1\" in\n" +
		"  serve) echo $$ > '" + pidFile + "'; exec sleep 120 ;;\n" +
		"  stop) exit 0 ;;\n" +
		"esac\n"
	if err := os.WriteFile(engine, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	r := &MacRun{Out: t.TempDir()}
	if _, ok := r.CountOpenAPI(engine); ok {
		t.Fatal("a daemon with no startup line must not count")
	}
	data, err := os.ReadFile(pidFile)
	if err != nil {
		t.Fatalf("engine never started: %v", err)
	}
	pid, err := strconv.Atoi(strings.TrimSpace(string(data)))
	if err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(10 * time.Second)
	for time.Now().Before(deadline) {
		if syscall.Kill(pid, 0) != nil {
			return
		}
		time.Sleep(100 * time.Millisecond)
	}
	syscall.Kill(pid, syscall.SIGKILL)
	t.Fatalf("engine process %d is still alive after the count", pid)
}
