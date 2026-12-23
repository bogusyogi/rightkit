package e2e

import (
	"errors"
	"io"
	"os/exec"
	"time"
)

var spawnTree func(cmd *exec.Cmd, rows, cols int) (io.ReadWriteCloser, func() int, func(time.Duration) error, error)

type TreeTerminal struct {
	*Terminal
	end func(time.Duration) error
}

func CommandTerminal(cmd *exec.Cmd, rows, cols int) (*TreeTerminal, error) {
	if spawnTree == nil {
		return nil, errors.New("a command terminal that owns its process tree needs Windows ConPTY")
	}
	master, wait, end, err := spawnTree(cmd, rows, cols)
	if err != nil {
		return nil, err
	}
	term := &Terminal{Cmd: cmd, master: master, notify: make(chan struct{}, 1)}
	go term.read()
	go func() {
		code := wait()
		term.mu.Lock()
		term.exited = true
		term.code = code
		term.mu.Unlock()
		term.wake()
	}()
	return &TreeTerminal{Terminal: term, end: end}, nil
}

func (t *TreeTerminal) End(grace time.Duration) error {
	if done, _ := t.Exited(); !done {
		grace = 0
	}
	err := t.end(grace)
	t.master.Close()
	return err
}
