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
