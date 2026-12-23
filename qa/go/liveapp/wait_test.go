package liveapp

import (
	"errors"
	"fmt"
	"runtime"
	"strings"
	"testing"
	"time"
)

type recorder struct{ failure string }

func (r *recorder) Helper()             {}
func (r *recorder) Logf(string, ...any) {}
func (r *recorder) Failed() bool        { return r.failure != "" }
func (r *recorder) Errorf(format string, args ...any) {
	r.failure = fmt.Sprintf(format, args...)
}
func (r *recorder) Fatalf(format string, args ...any) {
	r.Errorf(format, args...)
	runtime.Goexit()
}

func failureOf(run func(*recorder)) string {
	r := &recorder{}
	done := make(chan struct{})
	go func() {
		defer close(done)
		run(r)
	}()
	<-done
	return r.failure
}

func TestWaitUntilFailsTheTestAfterItsTimeout(t *testing.T) {
	start := time.Now()
	message := failureOf(func(r *recorder) {
		WaitUntil(r, "thing", 200*time.Millisecond, func() (int, bool, error) { return 0, false, errors.New("not yet") })
	})
	if !strings.HasPrefix(message, "thing: timed out") || !strings.HasSuffix(message, "last: not yet") {
		t.Fatalf("got %q", message)
	}
	if took := time.Since(start); took < 200*time.Millisecond {
		t.Fatalf("gave up after %v", took)
	}
}

func TestWaitUntilReturnsWhatCameTrue(t *testing.T) {
	calls := 0
	value := WaitUntil(t, "value", 5*time.Second, func() (int, bool, error) {
		calls++
		return calls, calls == 2, nil
	})
	if value != 2 {
		t.Fatalf("got %d", value)
	}
}
