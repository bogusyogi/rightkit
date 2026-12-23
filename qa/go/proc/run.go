//go:build windows || linux || darwin

package proc

import (
	"errors"
	"fmt"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

// RunOptions bounds a Run.
type RunOptions struct {
	Timeout   time.Duration
	StdoutCap int
	StderrCap int
}

// NewRunOptions caps each stream at 1 MiB.
func NewRunOptions(timeout time.Duration) RunOptions {
	return RunOptions{Timeout: timeout, StdoutCap: 1024 * 1024, StderrCap: 1024 * 1024}
}

// WithStdoutCap sets the most bytes kept of standard output.
func (o RunOptions) WithStdoutCap(n int) RunOptions { o.StdoutCap = n; return o }

// WithStderrCap sets the most bytes kept of standard error.
func (o RunOptions) WithStderrCap(n int) RunOptions { o.StderrCap = n; return o }

// RunOutput is the result of a Run.
type RunOutput struct {
	Status      ExitStatus
	TimedOut    bool
	PID         uint32
	MaxRSSBytes OptU64
	Stdout      CapturedOutput
	Stderr      CapturedOutput
}

// DrainWait is how long Run waits for the output streams after the tree is down.
const DrainWait = 2 * time.Second

// Run runs a contained command to its end or its timeout, then kills the tree.
func Run(t testing.TB, owned *OwnedCommand, input []byte, options RunOptions) (RunOutput, error) {
	t.Helper()
	command := *owned.command
	if input != nil {
		command.inMode = StdioPiped
	} else {
		command.inMode = StdioNull
	}
	command.outMode = StdioPiped
	command.errMode = StdioPiped
	runner := &OwnedCommand{command: &command, killOnExit: owned.killOnExit}
	child, err := runner.Spawn(t)
	if err != nil {
		return RunOutput{}, fmt.Errorf("spawn: %w", err)
	}
	pid := child.ID()
	var writer chan error
	if input != nil {
		stdin := child.TakeStdin()
		writer = make(chan error, 1)
		go func() {
			_, err := stdin.Write(input)
			_ = stdin.Close()
			if err != nil && IsBrokenPipe(err) {
				err = nil
			}
			writer <- err
		}()
	}
	stdout := CaptureOutput(child.TakeStdout(), options.StdoutCap)
	stderr := CaptureOutput(child.TakeStderr(), options.StderrCap)
	exited, err := child.WaitExitedTimeout(options.Timeout)
	if err != nil {
		_, _ = child.TerminateTree()
		return RunOutput{}, fmt.Errorf("wait: %w", err)
	}
	status, err := child.TerminateTree()
	if err != nil {
		return RunOutput{}, fmt.Errorf("terminate: %w", err)
	}
	out := stdout.FinishWithin(DrainWait)
	errOut := stderr.FinishWithin(DrainWait)
	if !stdout.IsFinished() || !stderr.IsFinished() {
		return RunOutput{}, fmt.Errorf("drain: an output stream of pid %d was still open %s after the tree was down", pid, e2e.RustDuration(DrainWait))
	}
	if err := stdout.TakeError(); err != nil {
		return RunOutput{}, fmt.Errorf("stdout: %w", err)
	}
	if err := stderr.TakeError(); err != nil {
		return RunOutput{}, fmt.Errorf("stderr: %w", err)
	}
	if writer != nil {
		select {
		case err := <-writer:
			if err != nil {
				return RunOutput{}, fmt.Errorf("stdin: %w", err)
			}
		case <-time.After(5 * time.Second):
			return RunOutput{}, errors.New("stdin: the writer did not stop within 5s after the tree was down")
		}
	}
	return RunOutput{
		Status:      status,
		TimedOut:    !exited,
		PID:         pid,
		MaxRSSBytes: child.ResourceUsage(),
		Stdout:      out,
		Stderr:      errOut,
	}, nil
}
