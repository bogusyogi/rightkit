package desktopinput

import (
	"errors"
	"flag"
	"fmt"
	"os"
	"os/signal"
	"sync"
	"syscall"
	"time"
)

// An interrupt and the test binary's timeout end the process without running deferred calls. Every
// lasting effect (keys down, speaker volume) is therefore undone on an interrupt, and none is started
// that would outlast the test's time.

const deadlineMargin = time.Second

var processStart = time.Now()

var interrupts struct {
	sync.Mutex
	once    sync.Once
	signals chan os.Signal
	undo    map[int]func()
	next    int
}

// onInterrupt runs undo, and every other registered one, before an interrupt ends the process.
func onInterrupt(undo func()) (done func()) {
	interrupts.once.Do(func() {
		interrupts.signals = make(chan os.Signal, 1)
		interrupts.undo = map[int]func(){}
		go func() {
			for range interrupts.signals {
				interrupts.Lock()
				for _, run := range interrupts.undo {
					run()
				}
				os.Exit(130)
			}
		}()
	})
	interrupts.Lock()
	defer interrupts.Unlock()
	if len(interrupts.undo) == 0 {
		signal.Notify(interrupts.signals, os.Interrupt, syscall.SIGTERM)
	}
	id := interrupts.next
	interrupts.next++
	interrupts.undo[id] = undo
	return func() {
		interrupts.Lock()
		defer interrupts.Unlock()
		delete(interrupts.undo, id)
		if len(interrupts.undo) == 0 {
			signal.Stop(interrupts.signals)
		}
	}
}

// undoable runs apply and returns its undo, which runs once: from the caller or from an interrupt.
// An interrupt during apply waits for it. When apply fails, what it returned is undone at once.
func undoable(apply func() (func() error, error)) (func() error, error) {
	var mu sync.Mutex
	var pending func() error
	run := func() error {
		mu.Lock()
		defer mu.Unlock()
		if pending == nil {
			return nil
		}
		undo := pending
		pending = nil
		return undo()
	}
	done := onInterrupt(func() {
		if err := run(); err != nil {
			fmt.Fprintln(os.Stderr, err)
		}
	})
	mu.Lock()
	undo, err := apply()
	pending = undo
	mu.Unlock()
	if err != nil {
		err = errors.Join(err, run())
		done()
		return nil, err
	}
	return func() error {
		defer done()
		return run()
	}, nil
}

// fits refuses an effect of length need that would not end a margin before the deadline.
func fits(need time.Duration, now, deadline time.Time) error {
	if left := deadline.Sub(now) - deadlineMargin; need > left {
		return fmt.Errorf("desktopinput: %s needed, %s left before the deadline", need, max(left, 0))
	}
	return nil
}

// fitsTestDeadline applies fits to -test.timeout, counted from process start (never later than the
// test binary's own count).
func fitsTestDeadline(need time.Duration) error {
	timeout := flag.Lookup("test.timeout")
	if timeout == nil {
		return nil
	}
	length, err := time.ParseDuration(timeout.Value.String())
	if err != nil || length <= 0 {
		return nil
	}
	return fits(need, time.Now(), processStart.Add(length))
}
