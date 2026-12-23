package e2e

import (
	"testing"
	"time"
)

func WaitUntil(timeout time.Duration, poll time.Duration, condition func() bool) bool {
	if poll == 0 {
		poll = 100 * time.Millisecond
	}
	deadline := time.Now().Add(timeout)
	for {
		if condition() {
			return true
		}
		if !time.Now().Before(deadline) {
			return false
		}
		time.Sleep(poll)
	}
}

func MustWaitUntil(t testing.TB, timeout time.Duration, what string, condition func() bool) {
	t.Helper()
	if !WaitUntil(timeout, 0, condition) {
		t.Fatalf("timed out after %s waiting for %s", timeout, what)
	}
}

func PollUntil[T any](deadline time.Time, step time.Duration, check func() (T, bool)) (T, bool) {
	for {
		if found, ok := check(); ok {
			return found, true
		}
		now := time.Now()
		if !now.Before(deadline) {
			var zero T
			return zero, false
		}
		left := deadline.Sub(now)
		if step < left {
			left = step
		}
		time.Sleep(left)
	}
}

func PollUntilTrue(deadline time.Time, step time.Duration, check func() bool) bool {
	_, ok := PollUntil(deadline, step, func() (struct{}, bool) { return struct{}{}, check() })
	return ok
}
