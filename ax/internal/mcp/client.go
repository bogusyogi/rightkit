// Package mcp is a JSON-RPC-over-stdio MCP client for auditing a server: it
// starts the server in an isolated environment, finds out which protocol era
// it speaks, lists every page of its tools, and classifies tool results.
package mcp

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os/exec"
	"strings"
	"sync"
	"time"

	"github.com/bogusyogi/rightkit/ax/internal/childenv"
	"github.com/bogusyogi/rightkit/ax/internal/proc"
)

const (
	defaultMaxBufferBytes      = 10 << 20 // one stdout line
	maxStderrBytes             = 1 << 20
	defaultMaxUnsolicited      = 500
	defaultMaxUnsolicitedBytes = 1 << 20
	closeGrace                 = 5 * time.Second
)

// Exit is how the server process ended.
type Exit struct {
	Code   *int   `json:"code"`
	Signal string `json:"signal,omitempty"`
}

// Unsolicited is the retained out-of-band traffic; Truncated says it is partial.
type Unsolicited struct {
	Messages     []any `json:"messages"`
	Truncated    bool  `json:"truncated"`
	DroppedCount int   `json:"droppedCount"`
}

type launchOptions struct {
	Command             string
	Args                []string
	Cwd                 string
	Timeout             time.Duration
	PassEnv             []string
	MaxBufferBytes      int
	MaxUnsolicited      int
	MaxUnsolicitedBytes int
}

type pendingCall struct {
	reply chan map[string]any
}

// server is one running child process and its RPC state.
type server struct {
	cmd       *exec.Cmd
	stdin     io.WriteCloser
	isolation *childenv.Isolated
	timeout   time.Duration

	mu          sync.Mutex
	nextID      int64
	pending     map[int64]pendingCall
	fatal       error
	meta        map[string]any
	stderr      strings.Builder
	stderrFull  bool
	unsolicited Unsolicited
	unsolBytes  int
	maxUnsol    int
	maxUnsolB   int

	exited chan struct{}
	exit   Exit
	closed bool
}

func launch(options launchOptions) (*server, error) {
	isolation, err := childenv.New(options.PassEnv)
	if err != nil {
		return nil, err
	}
	cmd := exec.Command(options.Command, options.Args...)
	cmd.Dir = options.Cwd
	cmd.Env = isolation.Env
	proc.Prepare(cmd)
	stdin, err := cmd.StdinPipe()
	if err == nil {
		var stdout, stderr io.ReadCloser
		if stdout, err = cmd.StdoutPipe(); err == nil {
			if stderr, err = cmd.StderrPipe(); err == nil {
				if err = cmd.Start(); err == nil {
					s := &server{
						cmd: cmd, stdin: stdin, isolation: isolation, timeout: options.Timeout,
						pending: map[int64]pendingCall{}, exited: make(chan struct{}),
						maxUnsol: orDefault(options.MaxUnsolicited, defaultMaxUnsolicited), maxUnsolB: orDefault(options.MaxUnsolicitedBytes, defaultMaxUnsolicitedBytes),
					}
					s.unsolicited.Messages = []any{}
					go s.run(stdout, stderr, orDefault(options.MaxBufferBytes, defaultMaxBufferBytes))
					return s, nil
				}
			}
		}
	}
	isolation.Cleanup()
	return nil, fmt.Errorf("child process error: %w", err)
}

func orDefault(value, fallback int) int {
	if value > 0 {
		return value
	}
	return fallback
}

func (s *server) run(stdout, stderr io.Reader, maxLine int) {
	stderrDone := make(chan struct{})
	go func() {
		defer close(stderrDone)
		buffer := make([]byte, 32*1024)
		for {
			n, err := stderr.Read(buffer)
			if n > 0 {
				s.mu.Lock()
				if !s.stderrFull {
					room := maxStderrBytes - s.stderr.Len()
					if n > room {
						s.stderr.Write(buffer[:room])
						s.stderrFull = true
					} else {
						s.stderr.Write(buffer[:n])
					}
				}
				s.mu.Unlock()
			}
			if err != nil {
				return
			}
		}
	}()

	scanner := bufio.NewScanner(stdout)
	scanner.Buffer(make([]byte, 64*1024), maxLine)
	for scanner.Scan() {
		line := strings.TrimSpace(scanner.Text())
		if line == "" {
			continue
		}
		var message any
		if err := json.Unmarshal([]byte(line), &message); err != nil {
			s.keepUnsolicited(map[string]any{"kind": "non-json", "line": truncate(line, 200)}, len(line))
			continue
		}
		s.dispatch(message, len(line))
	}
	if errors.Is(scanner.Err(), bufio.ErrTooLong) {
		s.failAll(fmt.Errorf("child process stdout exceeded %d bytes without a newline-terminated message; aborting to bound memory", maxLine))
		proc.KillTree(s.cmd)
		// Drain so the child is never blocked on a full pipe while it dies.
		_, _ = io.Copy(io.Discard, stdout)
	}
	<-stderrDone
	waitErr := s.cmd.Wait()
	var exit Exit
	var exitErr *exec.ExitError
	switch {
	case waitErr == nil:
		code := 0
		exit.Code = &code
	case errors.As(waitErr, &exitErr):
		if code := exitErr.ExitCode(); code >= 0 {
			exit.Code = &code
		} else {
			exit.Signal = proc.SignalName(exitErr)
			if exit.Signal == "" {
				exit.Signal = "killed"
			}
		}
	default:
		exit.Signal = "wait-failed"
	}
	s.mu.Lock()
	s.exit = exit
	s.mu.Unlock()
	code := "null"
	if exit.Code != nil {
		code = fmt.Sprint(*exit.Code)
	}
	signal := exit.Signal
	if signal == "" {
		signal = "null"
	}
	s.failAll(fmt.Errorf("child process exited (code=%s, signal=%s) before responding", code, signal))
	close(s.exited)
}

func (s *server) dispatch(message any, size int) {
	object, _ := message.(map[string]any)
	if object != nil {
		if id, ok := object["id"].(float64); ok {
			s.mu.Lock()
			call, waiting := s.pending[int64(id)]
			if waiting {
				delete(s.pending, int64(id))
			}
			s.mu.Unlock()
			if waiting {
				call.reply <- object
				return
			}
		}
	}
	s.keepUnsolicited(message, size)
}

func (s *server) keepUnsolicited(message any, size int) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if len(s.unsolicited.Messages) >= s.maxUnsol || s.unsolBytes+size > s.maxUnsolB {
		s.unsolicited.DroppedCount++
		s.unsolicited.Truncated = true
		return
	}
	s.unsolBytes += size
	s.unsolicited.Messages = append(s.unsolicited.Messages, message)
}

func (s *server) failAll(err error) {
	s.mu.Lock()
	if s.fatal == nil {
		s.fatal = err
	}
	waiting := s.pending
	s.pending = map[int64]pendingCall{}
	s.mu.Unlock()
	for _, call := range waiting {
		close(call.reply)
	}
}

func (s *server) useMeta(meta map[string]any) {
	s.mu.Lock()
	s.meta = meta
	s.mu.Unlock()
}

// request sends one JSON-RPC request and waits for its response. The
// returned map is the whole response message (with "result" or "error").
func (s *server) request(method string, params map[string]any, timeout time.Duration) (map[string]any, error) {
	if timeout <= 0 {
		timeout = s.timeout
	}
	s.mu.Lock()
	if s.fatal != nil {
		err := s.fatal
		s.mu.Unlock()
		return nil, err
	}
	if s.meta != nil {
		merged := map[string]any{}
		for key, value := range params {
			merged[key] = value
		}
		meta := map[string]any{}
		if existing, ok := params["_meta"].(map[string]any); ok {
			for key, value := range existing {
				meta[key] = value
			}
		}
		for key, value := range s.meta {
			meta[key] = value
		}
		merged["_meta"] = meta
		params = merged
	}
	if params == nil {
		params = map[string]any{}
	}
	s.nextID++
	id := s.nextID
	call := pendingCall{reply: make(chan map[string]any, 1)}
	s.pending[id] = call
	s.mu.Unlock()

	line, err := json.Marshal(map[string]any{"jsonrpc": "2.0", "id": id, "method": method, "params": params})
	if err == nil {
		_, err = s.stdin.Write(append(line, '\n'))
	}
	if err != nil {
		s.mu.Lock()
		delete(s.pending, id)
		fatal := s.fatal
		s.mu.Unlock()
		if fatal != nil {
			return nil, fatal
		}
		return nil, fmt.Errorf("failed to write to child stdin: %w", err)
	}

	timer := time.NewTimer(timeout)
	defer timer.Stop()
	select {
	case response, ok := <-call.reply:
		if !ok {
			s.mu.Lock()
			fatal := s.fatal
			s.mu.Unlock()
			return nil, fatal
		}
		return response, nil
	case <-timer.C:
		s.mu.Lock()
		delete(s.pending, id)
		s.mu.Unlock()
		return nil, fmt.Errorf("request timed out after %dms: %s", timeout.Milliseconds(), method)
	}
}

func (s *server) notify(method string) {
	line, err := json.Marshal(map[string]any{"jsonrpc": "2.0", "method": method})
	if err == nil {
		_, _ = s.stdin.Write(append(line, '\n'))
	}
}

// Stderr returns what the server wrote to stderr, capped at 1 MiB.
func (s *server) Stderr() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.stderrFull {
		return s.stderr.String() + "\n...[stderr truncated at 1MiB]"
	}
	return s.stderr.String()
}

// Unsolicited returns the retained out-of-band messages.
func (s *server) Unsolicited() Unsolicited {
	s.mu.Lock()
	defer s.mu.Unlock()
	copied := s.unsolicited
	copied.Messages = append([]any{}, s.unsolicited.Messages...)
	return copied
}

// Close ends the server: stdin is closed, then the process tree is killed if
// it has not exited within the grace period.
func (s *server) Close() Exit {
	s.mu.Lock()
	already := s.closed
	s.closed = true
	s.mu.Unlock()
	if !already {
		_ = s.stdin.Close()
		select {
		case <-s.exited:
		case <-time.After(closeGrace):
			proc.KillTree(s.cmd)
			select {
			case <-s.exited:
			case <-time.After(2 * time.Second):
			}
		}
		s.isolation.Cleanup()
	}
	select {
	case <-s.exited:
		s.mu.Lock()
		defer s.mu.Unlock()
		return s.exit
	default:
		return Exit{Signal: "killed-after-grace"}
	}
}

func truncate(text string, max int) string {
	runes := []rune(text)
	if len(runes) <= max {
		return text
	}
	return string(runes[:max])
}
