// Package programs is what the tests of a crate's built program share. Each folder below it holds the
// tests of one crate, run by that crate's gate workspace after its build.
package programs

import (
	"flag"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// asked counts the tests that wanted a program.
var asked atomic.Int32

// Main runs a package's tests. The one argument of the run ("go test ./programs/x -args <folder>") is
// Cargo's target folder. Without it the tests are skipped, so a plain "go test ./..." needs no Rust
// build.
//
// A run with the argument must have asked for a program: else a renamed test or a wrong -run pattern
// would pass with nothing checked.
func Main(m *testing.M) int {
	flag.Parse()
	code := m.Run()
	if code == 0 && flag.NArg() > 0 && asked.Load() == 0 {
		fmt.Fprintln(os.Stderr, "a folder of built programs was named, but no test used one")
		return 1
	}
	return code
}

// Path is the built program name. With the folder named, a missing program fails the test.
func Path(t testing.TB, name string) string {
	t.Helper()
	if flag.NArg() == 0 {
		t.Skip("no folder of built programs was named after -args")
	}
	dir := flag.Arg(0)
	if dir == "" {
		t.Fatal("the folder named after -args is empty")
	}
	asked.Add(1)
	if runtime.GOOS == "windows" {
		name += ".exe"
	}
	// Cargo puts a program built for a named target (CARGO_BUILD_TARGET, which the gate sets) one folder
	// deeper. Only that one place is this run's build: the folder keeps what earlier layouts left.
	// An empty CARGO_BUILD_TARGET adds no folder to the path.
	path := filepath.Join(dir, os.Getenv("CARGO_BUILD_TARGET"), "release", name)
	if _, err := os.Stat(path); err != nil {
		t.Fatalf("no built %s: %v", name, err)
	}
	return path
}

// Out is how one process ended.
type Out struct {
	Code           int
	Stdout, Stderr string
}

// Limit ends a process that hangs.
const Limit = 2 * time.Minute

// Run runs cmd to its end. A process that could not start, or ran over Limit, fails the test.
func Run(t testing.TB, cmd *exec.Cmd) Out {
	t.Helper()
	var stdout, stderr strings.Builder
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	cmd.WaitDelay = 5 * time.Second
	if err := cmd.Start(); err != nil {
		t.Fatalf("start %s: %v", filepath.Base(cmd.Path), err)
	}
	over := time.AfterFunc(Limit, func() { _ = cmd.Process.Kill() })
	err := cmd.Wait()
	if !over.Stop() {
		t.Fatalf("%s ran over %s", filepath.Base(cmd.Path), Limit)
	}
	if cmd.ProcessState == nil {
		t.Fatalf("wait for %s: %v", filepath.Base(cmd.Path), err)
	}
	return Out{Code: cmd.ProcessState.ExitCode(), Stdout: stdout.String(), Stderr: stderr.String()}
}

// Repository is the root of the checkout that holds this test.
func Repository(t testing.TB) string {
	t.Helper()
	dir, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	for ; ; dir = filepath.Dir(dir) {
		if _, err := os.Stat(filepath.Join(dir, ".gate.toml")); err == nil {
			return dir
		}
		if filepath.Dir(dir) == dir {
			t.Fatal("no .gate.toml above the test")
		}
	}
}
