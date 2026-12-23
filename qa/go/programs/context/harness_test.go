//go:build windows || linux || darwin

// Package context_test drives the built `membrane` program from outside, as a host does.
//
// The release binary reads no environment override for its stores: it finds its state root in the
// per-user data folders, and opens the Cortex store only from the host app's Helpers folder. So each
// test isolates itself the way a user's machine is laid out, below its own temporary folder.
package context_test

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/proc"
	"github.com/bogusyogi/rightkit/qa/go/programs"
)

// The exit codes are the public contract hosts depend on, so they are written out, not imported.
const (
	exitOK           = 0
	exitUserError    = 2
	exitNotAvailable = 3
)

const (
	// pipeGrace is how long an output pipe may stay open after its child ended.
	pipeGrace = 2 * time.Second
	// outputCap bounds what is kept of each stream.
	outputCap = 4 * 1024 * 1024
)

// TestMain fails a run that names a folder of built programs but never asked for one.
func TestMain(m *testing.M) { os.Exit(programs.Main(m)) }

// builtProgram is absolute, because the calls run in their own working folders.
func builtProgram(t testing.TB) string {
	t.Helper()
	path, err := filepath.Abs(programs.Path(t, "membrane"))
	if err != nil {
		t.Fatal(err)
	}
	return path
}

// installProgram puts a copy of the built binary where the host app puts it.
func installProgram(t testing.TB, home string) string {
	t.Helper()
	built := builtProgram(t)
	data, err := os.ReadFile(built)
	if err != nil {
		t.Fatal(err)
	}
	target := filepath.Join(home, "Contents", "Helpers", filepath.Base(built))
	if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(target, data, 0o755); err != nil {
		t.Fatal(err)
	}
	return target
}

// stateRootUnder is where the product keeps its state for a user with this home.
func stateRootUnder(home string) string {
	base := filepath.Join(home, ".local", "share")
	switch runtime.GOOS {
	case "windows":
		base = home
	case "darwin":
		base = filepath.Join(home, "Library", "Application Support")
	}
	// The host names the product folder when it builds; the crate's default applies otherwise.
	product := os.Getenv("RIGHTKIT_CONTEXT_PRODUCT_DIR")
	if product == "" {
		product = "rightkit-context"
	}
	return filepath.Join(base, "Orthic Labs", product, "state")
}

// isolate points every per-user data folder at home. The keychain and Apple's home lookup are
// shut off as well, so that no call can reach the real account.
func isolate(command *proc.Command, home string) {
	command.
		Env("HOME", home).
		Env("USERPROFILE", home).
		Env("APPDATA", home).
		Env("LOCALAPPDATA", home).
		Env("XDG_DATA_HOME", filepath.Join(home, ".local", "share")).
		Env("XDG_CACHE_HOME", filepath.Join(home, ".cache")).
		Env("XDG_CONFIG_HOME", filepath.Join(home, ".config")).
		Env("CFFIXED_USER_HOME", home).
		Env("RIGHTKIT_NO_KEYCHAIN", "1").
		EnvRemove("CLAUDE_CONFIG_DIR")
}

// guardIsolation refuses to start a program that would see any folder outside the fixture.
func guardIsolation(env []string, home string) error {
	values := map[string]string{}
	for _, entry := range env {
		key, value, _ := strings.Cut(entry, "=")
		if runtime.GOOS == "windows" {
			key = strings.ToUpper(key)
		}
		values[key] = value
	}
	if real, err := os.UserHomeDir(); err == nil && filepath.Clean(real) == filepath.Clean(home) {
		return errors.New("the fixture home is the real home")
	}
	if !filepath.IsAbs(home) {
		return fmt.Errorf("the fixture home %q is not absolute", home)
	}
	for _, key := range []string{"HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "CFFIXED_USER_HOME"} {
		if value := values[key]; value != home && !strings.HasPrefix(value, home+string(os.PathSeparator)) {
			return fmt.Errorf("%s=%q is not below the fixture home %s", key, value, home)
		}
	}
	if values["RIGHTKIT_NO_KEYCHAIN"] != "1" {
		return errors.New("the keychain is not shut off")
	}
	if _, ok := values["CLAUDE_CONFIG_DIR"]; ok {
		return errors.New("CLAUDE_CONFIG_DIR is still set")
	}
	return nil
}

// called is how one call ended.
type called struct {
	argv           string
	code           int // -1: the process did not exit by itself
	stdout, stderr string
	timedOut       bool
	pipesOpen      bool
	survivors      []uint32 // processes of the tree still running when the program ended
}

func (c called) String() string {
	notes := ""
	if c.timedOut {
		notes += "\n(deadline passed: the child and its descendants were terminated)"
	}
	if c.pipesOpen {
		notes += "\n(an output pipe is still held open by a descendant)"
	}
	if len(c.survivors) > 0 {
		notes += fmt.Sprintf("\n(descendants %v outlived the child; terminated)", c.survivors)
	}
	return fmt.Sprintf("%s: exit %d\nstdout: %s\nstderr: %s%s", c.argv, c.code,
		strings.TrimSpace(c.stdout), strings.TrimSpace(c.stderr), notes)
}

// contained runs one command with its whole process tree owned: a deadline, a failed test or a
// dying test process leaves nothing behind. It returns errors so that goroutines can use it.
func contained(command *proc.Command, input []byte, limit time.Duration) (called, error) {
	out := called{argv: filepath.Base(command.Program) + " " + strings.Join(command.Argv, " "), code: -1}
	if input == nil {
		command.Stdin(proc.StdioNull)
	} else {
		command.Stdin(proc.StdioPiped)
	}
	command.Stdout(proc.StdioPiped).Stderr(proc.StdioPiped)
	child, end, err := proc.Owned(command).KillOnParentExit(true).Start()
	if err != nil {
		return out, fmt.Errorf("spawn %s: %w", out.argv, err)
	}
	defer end()
	stdout := proc.CaptureOutput(child.TakeStdout(), outputCap)
	stderr := proc.CaptureOutput(child.TakeStderr(), outputCap)
	if input != nil {
		pipe := child.TakeStdin()
		go func() {
			// A child that exits before reading is judged by its exit code, not by the write.
			_, _ = pipe.Write(input)
			_ = pipe.Close()
		}()
	}
	exited, err := child.WaitExitedTimeout(limit)
	if err != nil {
		return out, fmt.Errorf("wait for %s: %w", out.argv, err)
	}
	if exited {
		// The leader is not reaped yet, so what else it left running can still be listed.
		if out.survivors, err = child.TreeMembers(); err != nil {
			return out, fmt.Errorf("list the tree of %s: %w", out.argv, err)
		}
	}
	status, err := child.TerminateTree()
	if err != nil {
		return out, fmt.Errorf("terminate %s: %w", out.argv, err)
	}
	kept := stdout.FinishWithin(pipeGrace)
	keptErr := stderr.FinishWithin(pipeGrace)
	out.pipesOpen = !stdout.IsFinished() || !stderr.IsFinished()
	out.stdout, out.stderr = string(kept.Bytes), string(keptErr.Bytes)
	out.timedOut = !exited
	if code, ok := status.Code().Get(); ok && exited {
		out.code = int(code)
	}
	if kept.Truncated || keptErr.Truncated {
		return out, fmt.Errorf("%s wrote more than %d bytes", out.argv, outputCap)
	}
	return out, nil
}

// finished fails a call that hung or left its output open.
func finished(c called, err error) (called, error) {
	if err == nil && (c.timedOut || c.pipesOpen) {
		err = errors.New(c.String())
	}
	return c, err
}

// run is one call of the built binary with home as the user's home and working folder.
func run(t testing.TB, home string, args ...string) called {
	t.Helper()
	command := proc.NewCommand(builtProgram(t)).Args(args...).CurrentDir(home)
	isolate(command, home)
	if err := guardIsolation(command.Environ(), home); err != nil {
		t.Fatal(err)
	}
	out, err := finished(contained(command, nil, programs.Limit))
	if err != nil {
		t.Fatal(err)
	}
	return out
}

// object reads exactly one JSON object.
func object(t testing.TB, text string, context any) map[string]any {
	t.Helper()
	var doc map[string]any
	if err := json.Unmarshal([]byte(text), &doc); err != nil || doc == nil {
		t.Fatalf("not one JSON object (%v): %s", err, context)
	}
	return doc
}

// at walks object keys and array indexes; anything missing is nil.
func at(value any, path ...any) any {
	for _, step := range path {
		switch key := step.(type) {
		case string:
			m, _ := value.(map[string]any)
			value = m[key]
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

// str is the string at the path, or "" when there is none.
func str(value any, path ...any) string {
	s, _ := at(value, path...).(string)
	return s
}
