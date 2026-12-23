package stepplugin

import (
	"bufio"
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/proc"
)

type linkHost struct {
	t    testing.TB
	dir  string
	kids map[string]*hostChild
}

type hostChild struct {
	tree *proc.Child
	in   *os.File
	mu   sync.Mutex
	out  []byte
	more chan struct{}
	done chan struct{} // closed when the output has ended
}

type spawnRequest struct {
	ID        uint64
	Op        string
	Program   string
	Args      []string
	Stdin     bool
	Child     string
	Data      string
	Until     string
	TimeoutMs uint64 `json:"timeout_ms"`
}

// HostedLink is a Link whose other end is the test itself, for a journey that calls the shared steps without a
// runner: it starts the programs the Link asks for, and the end of the test stops what is left of them.
func HostedLink(t testing.TB) *Link {
	asked, ask := io.Pipe()
	answers, answer := io.Pipe()
	h := &linkHost{t: t, dir: t.TempDir(), kids: map[string]*hostChild{}}
	served := make(chan struct{})
	go func() {
		defer close(served)
		h.serve(asked, answer)
	}()
	t.Cleanup(func() {
		ask.Close()
		<-served
		for id, c := range h.kids {
			if _, err := c.end(); err != nil {
				t.Errorf("stop child %s: %v", id, err)
			}
		}
	})
	return NewLink(answers, ask)
}

func (h *linkHost) serve(r io.Reader, w *io.PipeWriter) {
	lines, out := bufio.NewReader(r), json.NewEncoder(w)
	for {
		// The whole line, or the Link stays blocked writing its newline.
		line, err := lines.ReadBytes('\n')
		var m spawnRequest
		if err == nil {
			err = json.Unmarshal(line, &m)
		}
		if err != nil {
			w.CloseWithError(err)
			return
		}
		reply := map[string]any{"type": "spawn_result", "id": m.ID}
		if value, err := h.do(m); err != nil {
			reply["error"] = err.Error()
		} else {
			reply["value"] = value
		}
		if err := out.Encode(reply); err != nil {
			return
		}
	}
}

func (h *linkHost) do(m spawnRequest) (any, error) {
	if m.Op == "start" {
		return h.start(m)
	}
	c := h.kids[m.Child]
	if c == nil {
		return nil, fmt.Errorf("no child `%s`", m.Child)
	}
	limit := time.Duration(m.TimeoutMs) * time.Millisecond
	switch m.Op {
	case "write":
		if c.in == nil {
			return nil, fmt.Errorf("the input of `%s` is closed", m.Child)
		}
		_, err := io.WriteString(c.in, m.Data)
		return nil, err
	case "close_stdin":
		if c.in == nil {
			return nil, nil
		}
		return nil, c.in.Close()
	case "read":
		return c.read(m.Until, limit), nil
	case "wait":
		exited, err := c.tree.WaitExitedTimeout(limit)
		if err != nil || !exited {
			return map[string]any{"exited": false, "code": nil}, err
		}
		return c.end()
	case "kill":
		return c.end()
	}
	return nil, fmt.Errorf("no spawn operation `%s`", m.Op)
}

// start runs a program as the owner of its process tree, as the runner does.
func (h *linkHost) start(m spawnRequest) (any, error) {
	id := fmt.Sprintf("c%d", len(h.kids)+1)
	log := filepath.Join(h.dir, id+".stderr.log")
	stderr, err := os.Create(log)
	if err != nil {
		return nil, err
	}
	command := proc.NewCommand(m.Program).Args(m.Args...).
		Stdin(proc.StdioNull).Stdout(proc.StdioPiped).Stderr(proc.StdioPiped)
	if m.Stdin {
		command.Stdin(proc.StdioPiped)
	}
	tree, err := proc.Owned(command).KillOnParentExit(true).Spawn(h.t)
	if err != nil {
		stderr.Close()
		return nil, err
	}
	c := &hostChild{tree: tree, in: tree.TakeStdin(), more: make(chan struct{}, 1), done: make(chan struct{})}
	out, errs := tree.TakeStdout(), tree.TakeStderr()
	logged := make(chan struct{})
	go func() {
		defer close(logged)
		_, _ = io.Copy(stderr, errs) // a broken pipe is the end of it
		errs.Close()
		stderr.Close()
	}()
	go func() {
		_, _ = io.Copy(c, out)
		out.Close()
		<-logged
		close(c.done)
	}()
	h.kids[id] = c
	return map[string]any{"child": id, "pid": tree.ID(), "stderr_log": log}, nil
}

func (c *hostChild) Write(b []byte) (int, error) {
	c.mu.Lock()
	c.out = append(c.out, b...)
	c.mu.Unlock()
	select {
	case c.more <- struct{}{}:
	default:
	}
	return len(b), nil
}

// read answers with one line, anything, or all up to the end of the output.
func (c *hostChild) read(until string, limit time.Duration) map[string]any {
	late := time.After(limit)
	for timedOut := false; ; {
		exited := false
		select {
		case <-c.done:
			exited = true
		default:
		}
		c.mu.Lock()
		n, line := -1, 0
		if until == "line" {
			line = bytes.IndexByte(c.out, '\n') + 1
		}
		switch {
		case line > 0:
			n, exited = line, false
		case until == "any" && len(c.out) > 0:
			n, exited = len(c.out), false
		case exited || timedOut && until != "line":
			n = len(c.out)
		case timedOut:
			n = 0
		}
		if n >= 0 {
			text := string(c.out[:n])
			c.out = c.out[n:]
			c.mu.Unlock()
			if until == "line" {
				text = strings.TrimRight(text, "\r\n")
			}
			return map[string]any{"text": text, "eof": exited, "timed_out": timedOut && !exited}
		}
		c.mu.Unlock()
		select {
		case <-c.more:
		case <-c.done:
		case <-late:
			timedOut = true
		}
	}
}

// end kills what is left of the tree and reaps the child.
func (c *hostChild) end() (map[string]any, error) {
	status, err := c.tree.TerminateTree()
	if err != nil {
		return nil, err
	}
	if c.in != nil {
		c.in.Close() // already closed after `close_stdin`
	}
	select {
	case <-c.done:
	case <-time.After(5 * time.Second): // a process outside the tree still holds the output
	}
	var code any
	if n, ok := status.Code().Get(); ok {
		code = n
	}
	return map[string]any{"exited": true, "code": code}, nil
}
