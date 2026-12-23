//go:build windows || linux || darwin

package proc

import (
	"fmt"
	"os"
	"os/exec"
	"sort"
	"sync"
	"syscall"
	"testing"
	"time"
)

// Child is a running contained process.
type Child struct {
	cmd    *exec.Cmd
	pid    uint32
	stdin  *os.File
	stdout *os.File
	stderr *os.File
	plat   platformChild

	mu      sync.Mutex
	reaped  bool
	state   *os.ProcessState
	waitErr error
	maxRSS  OptU64
}

// Spawn starts the command contained and kills its tree when the test ends.
func (o *OwnedCommand) Spawn(t testing.TB) (*Child, error) {
	child, end, err := o.Start()
	if err != nil {
		return nil, err
	}
	t.Cleanup(end)
	return child, nil
}

// Start is Spawn outside a test: the caller runs end, which kills the tree, when
// it is done with the child.
func (o *OwnedCommand) Start() (child *Child, end func(), err error) {
	c := o.command
	cmd := c.ExecCmd()
	cmd.SysProcAttr = ownedSysProcAttr(o.killOnExit)
	child = &Child{cmd: cmd}
	var childEnds []*os.File
	closeChildEnds := func() {
		for _, f := range childEnds {
			_ = f.Close()
		}
	}
	// child is read before the returns below set the results to nil.
	started := child
	fail := func(err error) (*Child, func(), error) {
		closeChildEnds()
		started.closeParentEnds()
		return nil, nil, err
	}
	switch c.inMode {
	case StdioPiped:
		r, w, err := os.Pipe()
		if err != nil {
			return fail(err)
		}
		cmd.Stdin, child.stdin = r, w
		childEnds = append(childEnds, r)
	case StdioInherit:
		cmd.Stdin = os.Stdin
	}
	switch c.outMode {
	case StdioPiped:
		r, w, err := os.Pipe()
		if err != nil {
			return fail(err)
		}
		cmd.Stdout, child.stdout = w, r
		childEnds = append(childEnds, w)
	case StdioInherit:
		cmd.Stdout = os.Stdout
	}
	switch c.errMode {
	case StdioPiped:
		r, w, err := os.Pipe()
		if err != nil {
			return fail(err)
		}
		cmd.Stderr, child.stderr = w, r
		childEnds = append(childEnds, w)
	case StdioInherit:
		cmd.Stderr = os.Stderr
	}
	if err := child.startProcess(o.killOnExit); err != nil {
		return fail(err)
	}
	closeChildEnds()
	child.pid = uint32(cmd.Process.Pid)
	if err := child.afterStart(o.killOnExit); err != nil {
		_ = cmd.Process.Kill()
		_, _ = cmd.Process.Wait()
		child.closeParentEnds()
		return nil, nil, fmt.Errorf("contain pid %d: %w", child.pid, err)
	}
	return child, func() { _, _ = started.TerminateTree() }, nil
}

// EndSignal names the signal that ended the child. It is empty when the child
// exited by itself, is not reaped yet, or on Windows.
func (c *Child) EndSignal() string {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.state == nil {
		return ""
	}
	status, ok := c.state.Sys().(syscall.WaitStatus)
	if !ok || !status.Signaled() {
		return ""
	}
	return status.Signal().String()
}

func (c *Child) closeParentEnds() {
	for _, f := range []*os.File{c.stdin, c.stdout, c.stderr} {
		if f != nil {
			_ = f.Close()
		}
	}
}

// ID is the process id of the child.
func (c *Child) ID() uint32 { return c.pid }

// TakeStdin hands over the write end of a piped standard input.
func (c *Child) TakeStdin() *os.File { f := c.stdin; c.stdin = nil; return f }

// TakeStdout hands over the read end of a piped standard output.
func (c *Child) TakeStdout() *os.File { f := c.stdout; c.stdout = nil; return f }

// TakeStderr hands over the read end of a piped standard error.
func (c *Child) TakeStderr() *os.File { f := c.stderr; c.stderr = nil; return f }

func (c *Child) isReaped() bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.reaped
}

// WaitExitedTimeout waits up to limit for the child to exit, without reaping it.
func (c *Child) WaitExitedTimeout(limit time.Duration) (bool, error) {
	if c.isReaped() {
		return true, nil
	}
	return c.platformWaitExited(limit)
}

// TreeMembers lists the other processes of the tree, sorted.
func (c *Child) TreeMembers() ([]uint32, error) {
	pids, err := c.platformTreeMembers()
	if err != nil {
		return nil, err
	}
	kept := pids[:0]
	for _, p := range pids {
		if p != c.pid {
			kept = append(kept, p)
		}
	}
	sort.Slice(kept, func(i, j int) bool { return kept[i] < kept[j] })
	out := kept[:0]
	for i, p := range kept {
		if i == 0 || p != kept[i-1] {
			out = append(out, p)
		}
	}
	return out, nil
}

// TerminateTree kills the whole tree and reaps the child.
func (c *Child) TerminateTree() (ExitStatus, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.reaped {
		return ExitStatusOf(c.state), c.waitErr
	}
	if err := c.platformForceKill(); err != nil {
		return ExitStatus{}, err
	}
	state, err := c.cmd.Process.Wait()
	c.reaped = true
	c.state = state
	c.waitErr = err
	c.maxRSS = c.platformMaxRSS(state)
	c.platformRelease()
	return ExitStatusOf(state), err
}

// ResourceUsage is the peak resident size in bytes, known after TerminateTree.
func (c *Child) ResourceUsage() OptU64 {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.maxRSS
}
