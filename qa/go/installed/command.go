package installed

// An installed engine run as a person's shell would run it: one command a process, or as a sidecar.

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/proc"
)

// Answer is what one engine command printed and how it ended. JSON is nil when it printed no JSON object.
type Answer struct {
	Code proc.OptI32
	JSON map[string]any
}

// CommandLine runs one engine command as a process of its own. A process it leaves behind fails the test.
func CommandLine(t testing.TB, engine string, limit time.Duration, args ...string) Answer {
	t.Helper()
	what := strings.Join(args, " ")
	command := proc.NewCommand(engine).Args(args...).Stdin(proc.StdioNull).Stdout(proc.StdioPiped).Stderr(proc.StdioPiped)
	child, err := proc.Owned(command).KillOnParentExit(true).Spawn(t)
	if err != nil {
		t.Fatalf("start the engine for %s: %v", what, err)
	}
	stdout := proc.CaptureOutput(child.TakeStdout(), 1<<20)
	stderr := proc.CaptureOutput(child.TakeStderr(), 1<<20)
	status := EndedClean(t, child, what, limit)
	out := stdout.FinishWithin(proc.DrainWait)
	stderr.FinishWithin(proc.DrainWait)
	if err := stdout.TakeError(); err != nil {
		t.Fatalf("read the answer to %s: %v", what, err)
	}
	got := Answer{Code: status.Code()}
	// Malformed input may be answered with a usage text; the steps that need the JSON check it.
	if err := json.Unmarshal(out.Bytes, &got.JSON); err != nil {
		got.JSON = nil
	}
	return got
}

// EndedClean waits for the engine to exit by itself, and fails when it does not or when it leaves a process behind.
func EndedClean(t testing.TB, child *proc.Child, what string, limit time.Duration) proc.ExitStatus {
	t.Helper()
	exited, err := child.WaitExitedTimeout(limit)
	if err != nil {
		t.Fatalf("wait for the engine after %s: %v", what, err)
	}
	left, listed := child.TreeMembers()
	status, err := child.TerminateTree()
	if err != nil {
		t.Fatalf("end the engine after %s: %v", what, err)
	}
	if listed != nil {
		t.Fatalf("list what the engine left after %s: %v", what, listed)
	}
	if !exited {
		t.Fatalf("%s: the engine did not exit within %v", what, limit)
	}
	if len(left) > 0 {
		t.Fatalf("%s: the engine left processes behind: %v", what, left)
	}
	return status
}

// Sidecar is a running `--stdio` engine whose input the test can end. StartEngine is for one the test stops.
type Sidecar struct {
	child *proc.Child
	stdin io.WriteCloser
	*Client
}

// StartSidecar starts engine with `--stdio` and waits limit for its hello.
func StartSidecar(t testing.TB, engine string, limit time.Duration) *Sidecar {
	t.Helper()
	command := proc.NewCommand(engine).Arg("--stdio").Stdin(proc.StdioPiped).Stdout(proc.StdioPiped).Stderr(proc.StdioNull)
	child, err := proc.Owned(command).KillOnParentExit(true).Spawn(t)
	if err != nil {
		t.Fatalf("start the sidecar: %v", err)
	}
	stdin := child.TakeStdin()
	s := &Sidecar{child: child, stdin: stdin, Client: NewClient(child.TakeStdout(), stdin)}
	ctx, cancel := context.WithTimeout(context.Background(), limit)
	defer cancel()
	if _, err := s.Hello(ctx); err != nil {
		t.Fatalf("the sidecar's hello: %v", err)
	}
	return s
}

// Ask sends one command without parameters and returns its result, or the code it was refused with.
func (s *Sidecar) Ask(t testing.TB, method string, limit time.Duration) (map[string]any, string) {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), limit)
	defer cancel()
	raw, err := s.Call(ctx, method, map[string]any{})
	var refused *WireError
	if errors.As(err, &refused) {
		return nil, refused.Code
	}
	if err != nil {
		t.Fatalf("the sidecar's answer to %s: %v", method, err)
	}
	var result map[string]any
	if err := json.Unmarshal(raw, &result); err != nil {
		t.Fatalf("read the sidecar's answer to %s: %v", method, err)
	}
	return result, ""
}

// EndInput closes the sidecar's input and checks that it exits by itself within limit and leaves nothing behind.
func (s *Sidecar) EndInput(t testing.TB, limit time.Duration) {
	t.Helper()
	if err := s.stdin.Close(); err != nil {
		t.Fatalf("close the sidecar's input: %v", err)
	}
	EndedClean(t, s.child, "the sidecar's end of input", limit)
}
