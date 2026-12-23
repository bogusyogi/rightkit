//go:build windows || linux || darwin

package installed

import (
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/proc"
)

const stderrKept = 1 << 20

type tailBuffer struct {
	mu   sync.Mutex
	data []byte
}

func (t *tailBuffer) Write(p []byte) (int, error) {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.data = append(t.data, p...)
	if over := len(t.data) - stderrKept; over > 0 {
		t.data = append(t.data[:0], t.data[over:]...)
	}
	return len(p), nil
}

// EngineOptions describes the engine to start.
type EngineOptions struct {
	Program string
	Args    []string
	Dir     string
	// Env is the whole environment; nil inherits this process's.
	Env []string
	// Shutdown asks the engine to exit over its protocol; nil calls "shutdown".
	Shutdown func(context.Context, *Client) error
}

// Engine is an engine this run started, with its client.
type Engine struct {
	*Client

	child    *proc.Child
	stdin    *os.File
	stdout   *os.File
	stderr   *tailBuffer
	logged   chan struct{} // closed once the log is read to its end
	shutdown func(context.Context, *Client) error

	mu       sync.Mutex
	known    Tree
	browsers Tree
	captured bool
	reaped   bool
}

func setEnv(command *proc.Command, env []string) {
	fold := func(key string) string {
		if os.PathSeparator == '\\' {
			return strings.ToUpper(key)
		}
		return key
	}
	wanted := map[string]bool{}
	for _, entry := range env {
		key, _, _ := strings.Cut(entry, "=")
		wanted[fold(key)] = true
	}
	for _, entry := range os.Environ() {
		if key, _, _ := strings.Cut(entry, "="); key != "" && !wanted[fold(key)] {
			command.EnvRemove(key)
		}
	}
	for _, entry := range env {
		if key, value, _ := strings.Cut(entry, "="); key != "" {
			command.Env(key, value)
		}
	}
}

// StartTestEngine is StartEngine for a test: the engine's tree is killed at the
// latest when the test ends.
func StartTestEngine(t testing.TB, o EngineOptions) (*Engine, error) {
	t.Helper()
	e, err := StartEngine(o)
	if err != nil {
		return nil, err
	}
	t.Cleanup(e.kill)
	return e, nil
}

// StartEngine starts the engine contained. The caller must call Stop, which also
// proves it gone.
func StartEngine(o EngineOptions) (*Engine, error) {
	command := proc.NewCommand(o.Program).Args(o.Args...).CurrentDir(o.Dir).
		Stdin(proc.StdioPiped).Stdout(proc.StdioPiped).Stderr(proc.StdioPiped)
	if o.Env != nil {
		setEnv(command, o.Env)
	}
	child, _, err := proc.Owned(command).Start()
	if err != nil {
		return nil, fmt.Errorf("start engine: %w", err)
	}
	stdin, stdout, stderr := child.TakeStdin(), child.TakeStdout(), child.TakeStderr()
	e := &Engine{
		child:    child,
		stdin:    stdin,
		stdout:   stdout,
		stderr:   &tailBuffer{},
		logged:   make(chan struct{}),
		shutdown: o.Shutdown,
		known:    Tree{},
		browsers: Tree{},
	}
	if e.shutdown == nil {
		e.shutdown = func(ctx context.Context, c *Client) error {
			_, err := c.Call(ctx, "shutdown", nil)
			return err
		}
	}
	go func() {
		defer close(e.logged)
		_, _ = io.Copy(e.stderr, stderr)
		_ = stderr.Close()
	}()
	e.Client = NewClient(stdout, stdin)
	// Best effort: Stop captures again and fails if it never could.
	_ = e.capture()
	return e, nil
}

// PID is the engine's process id.
func (e *Engine) PID() uint32 { return e.child.ID() }

// CloseOutput closes this side of the engine's stdout, so the engine's next
// write fails. The client then counts as closed; Send still writes. On Windows
// the pipe closes only once the read under way returns.
func (e *Engine) CloseOutput() error { return e.stdout.Close() }

// WaitExited waits up to limit for the engine to exit by itself. It does not reap it.
func (e *Engine) WaitExited(limit time.Duration) (bool, error) {
	return e.child.WaitExitedTimeout(limit)
}

// kill ends the tree without proof, for a test that never reached Stop.
func (e *Engine) kill() {
	e.mu.Lock()
	defer e.mu.Unlock()
	if _, err := e.child.TerminateTree(); err == nil {
		e.reaped = true
		_ = e.stdin.Close()
	}
}

// Stderr is the last of what the engine logged, at most 1 MiB.
func (e *Engine) Stderr() string {
	e.stderr.mu.Lock()
	defer e.stderr.mu.Unlock()
	return string(e.stderr.data)
}

// capture adds the engine's descendants and group to its tree, while the leader
// is not reaped and its id is therefore its own.
func (e *Engine) capture() error {
	if e.reaped {
		return nil
	}
	rows, err := readTable()
	if err != nil {
		return err
	}
	pid := e.child.ID()
	// The leader's first identity is kept: once exited it shows another command
	// line ("<defunct>" on macOS), and nothing else can hold its id yet.
	if row, ok := byPID(rows)[pid]; ok {
		if _, had := e.known[pid]; !had {
			e.known[pid] = row
		}
	}
	ExtendTree(rows, []uint32{pid}, e.known)
	for _, row := range rows {
		if row.PGID == pid && row.PID != pid {
			e.known[row.PID] = row
		}
	}
	e.captured = true
	return nil
}

// engineLeft lists what of the engine's tree is still there, the leader aside.
// Members of its process group count whatever their command line has become.
func engineLeft(known Tree, rows []Row, leader uint32) []Row {
	out := slices.DeleteFunc(survivors(known, rows), func(r Row) bool { return r.PID == leader })
	for _, row := range rows {
		if row.PGID == leader && row.PID != leader && !slices.ContainsFunc(out, func(r Row) bool { return r.PID == row.PID }) {
			out = append(out, row)
		}
	}
	return out
}

// settle waits up to limit for the tree to empty. ok is false when the process
// table could not be read.
func (e *Engine) settle(limit time.Duration, leader uint32) (left []Row, ok bool) {
	for deadline := time.Now().Add(limit); ; time.Sleep(50 * time.Millisecond) {
		rows, err := readTable()
		if err == nil {
			left = engineLeft(e.known, rows, leader)
			if len(left) == 0 {
				return nil, true
			}
		}
		if !time.Now().Before(deadline) {
			return left, err == nil
		}
	}
}

// StopOptions names the run's browsers. NoBrowser says the engine starts none;
// without it, folders or a marker are required.
type StopOptions struct {
	Reason         string
	BrowserDirs    []string
	BrowserMarkers []string
	NoBrowser      bool
	// ShutdownLimit bounds the shutdown request; 5s when zero.
	ShutdownLimit time.Duration
}

// Step is one step of a stop.
type Step struct {
	Name   string `json:"name"`
	Result string `json:"result"`
}

// StopRecord reports a stop. A run fails unless Clean.
type StopRecord struct {
	Reason           string   `json:"reason"`
	PID              uint32   `json:"pid"`
	Requested        bool     `json:"requested"`
	ShutdownError    string   `json:"shutdown_error,omitempty"`
	ExitCode         *int32   `json:"exit_code"`
	Signal           string   `json:"signal,omitempty"` // what ended it, when no exit code
	Steps            []Step   `json:"steps"`
	Cleaned          bool     `json:"cleaned"`
	LeftBehind       []Row    `json:"left_behind,omitempty"`
	TreeGone         bool     `json:"tree_confirmed_gone"`
	BrowserProcesses []Row    `json:"browser_processes"`
	BrowserTreeGone  bool     `json:"browser_tree_confirmed_gone"`
	Errors           []string `json:"errors,omitempty"`
}

// Clean is a reaped engine with nothing of either tree left behind.
func (r StopRecord) Clean() bool {
	return r.Cleaned && r.TreeGone && r.BrowserTreeGone && len(r.LeftBehind) == 0
}

// Stop ends the engine: shutdown request, TERM, KILL, then proof that its tree
// and the run's browser tree are gone. The error is non-nil unless Clean.
func (e *Engine) Stop(o StopOptions) (StopRecord, error) {
	e.mu.Lock()
	defer e.mu.Unlock()
	pid := e.child.ID()
	r := StopRecord{Reason: o.Reason, PID: pid}
	step := func(name, result string) { r.Steps = append(r.Steps, Step{name, result}) }
	note := func(err error) {
		if err != nil {
			r.Errors = append(r.Errors, err.Error())
		}
	}
	anchors := BrowserAnchors{Dirs: o.BrowserDirs, Markers: o.BrowserMarkers}
	browserErr := error(nil)
	if !o.NoBrowser {
		_, browserErr = anchors.clean()
		note(browserErr)
	}
	captureBrowsers := func() bool {
		rows, err := readTable()
		if err != nil {
			note(err)
			return false
		}
		return CaptureBrowser(e.browsers, rows, anchors) == nil
	}
	exited := func(limit time.Duration) bool {
		done, err := e.child.WaitExitedTimeout(limit)
		note(err)
		return done && err == nil
	}

	note(e.capture())
	if !o.NoBrowser && browserErr == nil {
		captureBrowsers()
	}

	if e.reaped || exited(0) {
		step("shutdown", "not sent: the engine had exited")
	} else {
		limit := o.ShutdownLimit
		if limit == 0 {
			limit = 5 * time.Second
		}
		ctx, cancel := context.WithTimeout(context.Background(), limit)
		err := e.shutdown(ctx, e.Client)
		cancel()
		if err != nil {
			r.ShutdownError = err.Error()
			step("shutdown", "failed")
		} else {
			r.Requested = true
			step("shutdown", "answered")
		}
	}
	gone := e.reaped || exited(time.Second)
	note(e.capture())

	switch {
	case gone:
		step("TERM", "not needed")
	case !hasTerm:
		step("TERM", "none on Windows")
	default:
		note(termGroup(pid))
		gone = exited(500 * time.Millisecond)
		step("TERM", fmt.Sprintf("sent to the group; exited: %t", gone))
		note(e.capture())
	}

	// An engine that exited must have taken its tree with it. KILL removes the
	// evidence, so a check that could not be made fails the stop.
	blind := false
	if gone {
		left, ok := e.settle(time.Second, pid)
		if !ok {
			blind = true
			note(errors.New("leftover check not made: the process table could not be read"))
		}
		r.LeftBehind = left
	}
	// The last look at the group while its id is still the leader's.
	note(e.capture())

	status, err := e.child.TerminateTree()
	if err != nil {
		note(err)
		step("KILL", "failed")
	} else {
		e.reaped = true
		r.Cleaned = true
		if code, ok := status.Code().Get(); ok {
			r.ExitCode = &code
		}
		r.Signal = e.child.EndSignal()
		step("KILL", "group or job killed and engine reaped")
		_ = e.stdin.Close()
	}

	switch {
	case o.NoBrowser:
		r.BrowserTreeGone = true
		step("browsers", "none expected")
	case browserErr != nil:
		step("browsers", "not searched")
	default:
		// Twice: a browser may start another while the first ones end.
		for range 2 {
			if !captureBrowsers() {
				r.BrowserTreeGone = false
				break
			}
			var problems []string
			r.BrowserTreeGone, problems = StopKnown(e.browsers)
			r.Errors = append(r.Errors, problems...)
		}
		step("browsers", fmt.Sprintf("%d captured; gone: %t", len(e.browsers), r.BrowserTreeGone))
	}
	for _, row := range e.browsers {
		r.BrowserProcesses = append(r.BrowserProcesses, row)
	}
	slices.SortFunc(r.BrowserProcesses, func(a, b Row) int { return int(a.PID) - int(b.PID) })

	// The leader is reaped now, so its own row counts too: only an identity match
	// could keep it in the list.
	leader := uint32(0)
	if !r.Cleaned {
		leader = pid
	}
	// mine are captured identities; left adds rows that only share the group id,
	// which after the reap may be another program's: reported, never signalled.
	var left, mine []Row
	ok := false
	for deadline := time.Now().Add(time.Second); ; time.Sleep(50 * time.Millisecond) {
		rows, err := readTable()
		ok = err == nil
		if ok {
			mine = slices.DeleteFunc(survivors(e.known, rows), func(r Row) bool { return leader != 0 && r.PID == leader })
			left = slices.Clone(mine)
			for _, row := range engineLeft(e.known, rows, pid) {
				if !slices.ContainsFunc(left, func(r Row) bool { return r.PID == row.PID }) {
					left = append(left, row)
				}
			}
		}
		if (ok && len(left) == 0) || !time.Now().Before(deadline) {
			note(err)
			break
		}
	}
	r.TreeGone = e.captured && !blind && ok && len(left) == 0 && r.Cleaned
	step("engine tree", fmt.Sprintf("gone: %t", r.TreeGone))
	for _, row := range left {
		if !slices.ContainsFunc(r.LeftBehind, func(r Row) bool { return r.PID == row.PID }) {
			r.LeftBehind = append(r.LeftBehind, row)
		}
	}
	// Still a failure, but not left running.
	stray := Tree{}
	for _, row := range mine {
		stray[row.PID] = row
	}
	_, problems := StopKnown(stray)
	r.Errors = append(r.Errors, problems...)

	// The last lines of the log may still be on their way.
	select {
	case <-e.logged:
	case <-time.After(2 * time.Second):
		note(errors.New("the engine's log was not read to its end"))
	}

	if !r.Clean() {
		return r, errors.New("the engine's processes were not stopped cleanly: see the stop record")
	}
	return r, nil
}
