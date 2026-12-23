package e2e

import (
	"bytes"
	"io"
	"os"
	"os/exec"
	"regexp"
	"strings"
	"sync"
	"testing"
	"time"
)

const (
	ScreenRows = 45
	ScreenCols = 130
)

type Terminal struct {
	T      testing.TB
	Cmd    *exec.Cmd
	master io.ReadWriteCloser

	mu     sync.Mutex
	seen   []byte
	closed bool
	exited bool
	code   int
	notify chan struct{}
}

type TerminalOptions struct {
	Dir    string
	Env    map[string]string
	Binary string
	Rows   int
	Cols   int
}

func (s *Sandbox) Terminal(opts TerminalOptions, args ...string) *Terminal {
	s.T.Helper()
	term, err := s.TryTerminal(opts, args...)
	if err != nil {
		s.T.Skipf("no PTY here: %v", err)
	}
	return term
}

var spawnNative func(s *Sandbox, cmd *exec.Cmd, rows, cols int) (io.ReadWriteCloser, func() int, error)

func (s *Sandbox) TryTerminal(opts TerminalOptions, args ...string) (*Terminal, error) {
	rows, cols := opts.Rows, opts.Cols
	if rows == 0 {
		rows = ScreenRows
	}
	if cols == 0 {
		cols = ScreenCols
	}
	binary := opts.Binary
	if binary == "" {
		binary = s.Binary
	}
	cmd := exec.Command(binary, args...)
	cmd.Dir = s.WS
	if opts.Dir != "" {
		cmd.Dir = opts.Dir
	}
	cmd.Env = s.environ(opts.Env)
	spawn := spawnPTY
	if spawnNative != nil {
		spawn = spawnNative
	}
	master, wait, err := spawn(s, cmd, rows, cols)
	if err != nil {
		return nil, err
	}
	s.Track(cmd)
	term := &Terminal{T: s.T, Cmd: cmd, master: master, notify: make(chan struct{}, 1)}
	go term.read()
	go func() {
		code := wait()
		term.mu.Lock()
		term.exited = true
		term.code = code
		term.mu.Unlock()
		term.wake()
	}()
	s.T.Cleanup(term.Close)
	return term, nil
}

func spawnPTY(s *Sandbox, cmd *exec.Cmd, rows, cols int) (io.ReadWriteCloser, func() int, error) {
	master, slave, err := openPTY()
	if err != nil {
		return nil, nil, err
	}
	setWinsize(slave, rows, cols)
	if s.runAs.Switched() {
		chownFile(slave, s.runAs)
	}
	cmd.Stdin, cmd.Stdout, cmd.Stderr = slave, slave, slave
	s.prepare(cmd, true)
	controllingTerminal(cmd)
	if err := cmd.Start(); err != nil {
		master.Close()
		slave.Close()
		return nil, nil, err
	}
	slave.Close()
	wait := func() int {
		if err := cmd.Wait(); err != nil {
			if exit, ok := err.(*exec.ExitError); ok {
				return exit.ExitCode()
			}
			return -1
		}
		return 0
	}
	return master, wait, nil
}

func (t *Terminal) Resize(rows, cols int) error {
	if console, ok := t.master.(interface{ Resize(rows, cols int) error }); ok {
		return console.Resize(rows, cols)
	}
	if file, ok := t.master.(*os.File); ok {
		return setWinsize(file, rows, cols)
	}
	return os.ErrInvalid
}

func (t *Terminal) read() {
	buffer := make([]byte, 65536)
	for {
		n, err := t.master.Read(buffer)
		if n > 0 {
			t.mu.Lock()
			t.seen = append(t.seen, buffer[:n]...)
			t.mu.Unlock()
			t.wake()
		}
		if err != nil {
			t.mu.Lock()
			t.closed = true
			t.mu.Unlock()
			t.wake()
			return
		}
	}
}

func (t *Terminal) wake() {
	select {
	case t.notify <- struct{}{}:
	default:
	}
}

func (t *Terminal) Seen() []byte {
	t.mu.Lock()
	defer t.mu.Unlock()
	return append([]byte(nil), t.seen...)
}

func (t *Terminal) Closed() bool {
	t.mu.Lock()
	defer t.mu.Unlock()
	return t.closed
}

func (t *Terminal) Exited() (bool, int) {
	t.mu.Lock()
	defer t.mu.Unlock()
	return t.exited, t.code
}

func (t *Terminal) WaitExit(d time.Duration) (bool, int) {
	deadline := time.Now().Add(d)
	for time.Now().Before(deadline) {
		if done, code := t.Exited(); done {
			return true, code
		}
		select {
		case <-t.notify:
		case <-time.After(100 * time.Millisecond):
		}
	}
	return t.Exited()
}

func (t *Terminal) Pump(d time.Duration) bool {
	deadline := time.Now().Add(d)
	for time.Now().Before(deadline) {
		if t.Closed() {
			return false
		}
		select {
		case <-t.notify:
		case <-time.After(time.Until(deadline)):
		}
	}
	return !t.Closed()
}

func (t *Terminal) PumpUntil(d time.Duration, needle string, count int) bool {
	if count < 1 {
		count = 1
	}
	return t.WaitFor(needle, d, t.Mark(), count) || t.WaitFor(needle, 0, 0, count)
}

func (t *Terminal) Write(text string) {
	t.master.Write([]byte(text))
}

func (t *Terminal) Key(key string) {
	t.master.Write([]byte(key))
}

func (t *Terminal) Send(text string) {
	t.master.Write([]byte(text))
	t.Pump(time.Second)
	t.master.Write([]byte("\r"))
}

func (t *Terminal) Mark() int {
	t.mu.Lock()
	defer t.mu.Unlock()
	return len(t.seen)
}

func (t *Terminal) since(mark int) []byte {
	t.mu.Lock()
	defer t.mu.Unlock()
	if mark > len(t.seen) {
		mark = len(t.seen)
	}
	return append([]byte(nil), t.seen[mark:]...)
}

func (t *Terminal) WaitFor(needle string, d time.Duration, since, count int) bool {
	if count < 1 {
		count = 1
	}
	deadline := time.Now().Add(d)
	for {
		if bytes.Count(t.since(since), []byte(needle)) >= count {
			return true
		}
		if !time.Now().Before(deadline) || t.Closed() {
			return bytes.Count(t.since(since), []byte(needle)) >= count
		}
		select {
		case <-t.notify:
		case <-time.After(500 * time.Millisecond):
		}
	}
}

var (
	textControl = regexp.MustCompile("\x1b\\[[0-9;?<>]*[ -/]*[@-~]|\x1b\\][^\x07]*\x07")
	boxDrawing  = regexp.MustCompile("[─│┌┐└┘]+")
	whitespace  = regexp.MustCompile(`\s+`)
)

func (t *Terminal) TextSince(since int) string {
	raw := strings.ToValidUTF8(string(t.since(since)), "�")
	raw = textControl.ReplaceAllString(raw, "")
	return whitespace.ReplaceAllString(boxDrawing.ReplaceAllString(raw, " "), " ")
}

func (t *Terminal) WaitText(needle string, d time.Duration, since int) bool {
	deadline := time.Now().Add(d)
	for {
		if strings.Contains(t.TextSince(since), needle) {
			return true
		}
		if !time.Now().Before(deadline) || t.Closed() {
			return strings.Contains(t.TextSince(since), needle)
		}
		select {
		case <-t.notify:
		case <-time.After(500 * time.Millisecond):
		}
	}
}

func (t *Terminal) WaitAnyText(needles []string, d time.Duration, since int) (string, bool) {
	deadline := time.Now().Add(d)
	for {
		text := t.TextSince(since)
		for _, needle := range needles {
			if strings.Contains(text, needle) {
				return needle, true
			}
		}
		if !time.Now().Before(deadline) || t.Closed() {
			return "", false
		}
		select {
		case <-t.notify:
		case <-time.After(500 * time.Millisecond):
		}
	}
}

func (t *Terminal) Screen() []string {
	return RenderScreen(t.Seen(), ScreenRows, ScreenCols)
}

func (t *Terminal) ScreenText() string {
	return strings.Join(t.Screen(), "\n")
}

func (t *Terminal) Close() {
	if done, _ := t.Exited(); !done && t.Cmd.Process != nil {
		killGroup(t.Cmd.Process.Pid)
	}
	t.master.Close()
}

type Tui struct {
	*Terminal
	SB *Sandbox
}

type TuiOptions struct {
	Model        string
	KeepRoute    bool
	AsUser       bool
	ExtraEnv     map[string]string
	Sandbox      *Sandbox
	NoModelFlag  bool
	SkipTrustKey bool
}

func NewTui(t testing.TB, opts TuiOptions, flags ...string) *Tui {
	t.Helper()
	model := opts.Model
	if model == "" {
		model = product.Model
	}
	sb := opts.Sandbox
	if sb == nil {
		sb = NewProvider(t)
	}
	if opts.AsUser {
		sb.Unprivileged()
	}
	sb.TrustWorkspace()
	for k, v := range opts.ExtraEnv {
		sb.Env[k] = v
	}
	if model != product.Model && !opts.KeepRoute {
		if config, ok := sb.ReadFile(product.RouteFile); ok {
			sb.WriteFile(product.RouteFile, strings.ReplaceAll(config, product.Model, model))
		}
	}
	args := append([]string{}, flags...)
	if !opts.NoModelFlag {
		args = append(args, "--model", product.RouteProvider+"::"+model)
	}
	term := sb.Terminal(TerminalOptions{}, args...)
	tui := &Tui{Terminal: term, SB: sb}
	tui.Pump(6 * time.Second)
	if !opts.SkipTrustKey && bytes.Contains(tui.Seen(), []byte(product.TrustQuestion)) {
		tui.Key("y")
		Expect(t, tui.WaitFor(product.TrustConfirmation, 10*time.Second, 0, 1), "the trust prompt did not accept `y`")
	}
	return tui
}

func (s *Sandbox) TrustWorkspace() {
	s.T.Helper()
	term, err := s.TryTerminal(TerminalOptions{}, product.TrustCommand)
	if err != nil {
		s.T.Skipf("no PTY here to answer `%s`: %v", product.trustLine(), err)
	}
	term.Write("y\n")
	done, code := term.WaitExit(30 * time.Second)
	text := string(term.Seen())
	term.Close()
	if s.runAs.Switched() && strings.Contains(text, product.StateUnavailable) {
		s.T.Skipf("the test account has no home directory here, so %s has no state directory; use an account with a normal home", product.Name)
	}
	if !done {
		s.T.Fatalf("`%s` hung: %q", product.trustLine(), Tail(strings.Join(strings.Fields(text), " "), 300))
	}
	if code != 0 && s.runAs != s.Account {
		s.T.Skipf("`%s` failed as %s (exit %d): %q", product.trustLine(), describeAccount(s.runAs), code, Tail(text, 300))
	}
}

func (s *Sandbox) TrustAtTerminal() {
	s.T.Helper()
	term := s.Terminal(TerminalOptions{}, product.TrustCommand)
	term.Write("y\n")
	done, code := term.WaitExit(30 * time.Second)
	Expect(s.T, done && code == 0, "`%s` at a terminal failed (%d): %q", product.trustLine(), code, Tail(string(term.Seen()), 300))
}

func WaitCommandListed(tui *Terminal, typed, description string, d time.Duration) bool {
	deadline := time.Now().Add(d)
	for time.Now().Before(deadline) {
		since := tui.Mark()
		tui.Key(typed)
		if tui.WaitText(description, 3*time.Second, since) {
			tui.Key("\x15")
			tui.Pump(300 * time.Millisecond)
			return true
		}
		tui.Key("\x15")
		tui.Pump(300 * time.Millisecond)
	}
	return false
}
