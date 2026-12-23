package e2e

import (
	"syscall"
	"time"
)

// Term is a driven terminal program, whatever hosts it.
type Term interface {
	Pump(d time.Duration) bool
	Mark() int
	Key(key string)
	Send(text string)
	Seen() []byte
	TextSince(since int) string
	WaitText(needle string, d time.Duration, since int) bool
	Screen() []string
	Exited() (bool, int)
	WaitExit(d time.Duration) (bool, int)
	Closed() bool
	Close()
}

// SignalPID asks a process to stop (SIGTERM), or kills it.
func SignalPID(pid int, kill bool) error {
	if kill {
		return signalProcess(pid, syscall.SIGKILL)
	}
	return signalProcess(pid, syscall.SIGTERM)
}
