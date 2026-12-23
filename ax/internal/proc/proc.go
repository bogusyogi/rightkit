// Package proc starts audited child processes so that the whole process
// tree can be ended, and runs one-shot commands with bounded output and time.
package proc

import (
	"bytes"
	"errors"
	"io"
	"os/exec"
	"sync"
	"time"
)

// Outcome is how a one-shot command ended.
type Outcome struct {
	Stdout          []byte
	Stderr          []byte
	ExitCode        int    // -1 when the process did not exit normally
	Signal          string // set when ended by a signal or killed by us
	TimedOut        bool
	OutputTooLarge  string // "stdout" or "stderr" when a stream passed the cap
	StartError      error  // the program could not be started
	DurationRounded time.Duration
}

// RunOptions describes a one-shot command. No shell is ever involved.
type RunOptions struct {
	Command  string
	Args     []string
	Dir      string
	Env      []string
	Stdin    []byte
	Timeout  time.Duration
	MaxBytes int // per stream; 0 means 1 MiB
}

type capped struct {
	mu       sync.Mutex
	buffer   bytes.Buffer
	max      int
	overflow func()
	tripped  bool
}

func (c *capped) Write(data []byte) (int, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.tripped {
		return len(data), nil
	}
	room := c.max - c.buffer.Len()
	if len(data) > room {
		c.buffer.Write(data[:room])
		c.tripped = true
		c.overflow()
		return len(data), nil
	}
	c.buffer.Write(data)
	return len(data), nil
}

// Run starts the command, feeds it stdin, and waits for it to end, for the
// timeout to pass, or for a stream to pass the cap. On timeout or overflow
// the whole process tree is ended.
func Run(options RunOptions) Outcome {
	max := options.MaxBytes
	if max <= 0 {
		max = 1 << 20
	}
	started := time.Now()
	cmd := exec.Command(options.Command, options.Args...)
	cmd.Dir = options.Dir
	cmd.Env = options.Env
	Prepare(cmd)
	var outcome Outcome
	var once sync.Once
	var overflowed string
	trip := func(stream string) func() {
		return func() {
			once.Do(func() {
				overflowed = stream
				KillTree(cmd)
			})
		}
	}
	stdout := &capped{max: max, overflow: trip("stdout")}
	stderr := &capped{max: max, overflow: trip("stderr")}
	cmd.Stdout = stdout
	cmd.Stderr = stderr
	// A child that leaves a grandchild holding the pipes must not hold Wait open.
	cmd.WaitDelay = 2 * time.Second
	stdin, err := cmd.StdinPipe()
	if err != nil {
		outcome.StartError = err
		outcome.ExitCode = -1
		return outcome
	}
	if err := cmd.Start(); err != nil {
		outcome.StartError = err
		outcome.ExitCode = -1
		return outcome
	}
	go func() {
		_, _ = io.Copy(stdin, bytes.NewReader(options.Stdin))
		_ = stdin.Close()
	}()
	var timer *time.Timer
	timedOut := false
	var timerMu sync.Mutex
	if options.Timeout > 0 {
		timer = time.AfterFunc(options.Timeout, func() {
			timerMu.Lock()
			timedOut = true
			timerMu.Unlock()
			KillTree(cmd)
		})
	}
	waitErr := cmd.Wait()
	if timer != nil {
		timer.Stop()
	}
	timerMu.Lock()
	outcome.TimedOut = timedOut
	timerMu.Unlock()
	outcome.OutputTooLarge = overflowed
	outcome.Stdout = stdout.buffer.Bytes()
	outcome.Stderr = stderr.buffer.Bytes()
	outcome.DurationRounded = time.Since(started).Round(time.Millisecond)
	outcome.ExitCode = 0
	var exitErr *exec.ExitError
	switch {
	case waitErr == nil:
	case errors.As(waitErr, &exitErr):
		outcome.ExitCode = exitErr.ExitCode()
		if outcome.ExitCode < 0 {
			outcome.Signal = SignalName(exitErr)
		}
	default:
		// WaitDelay expired or an I/O error: the process itself may have exited cleanly.
		if cmd.ProcessState != nil {
			outcome.ExitCode = cmd.ProcessState.ExitCode()
		} else {
			outcome.ExitCode = -1
		}
	}
	return outcome
}
