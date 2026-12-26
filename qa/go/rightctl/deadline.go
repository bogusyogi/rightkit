package rightctl

import (
	"testing"
	"time"
)

// deadline is when go test's -timeout ends the program; false when it has none.
func deadline(t testing.TB) (time.Time, bool) {
	limited, ok := t.(interface{ Deadline() (time.Time, bool) })
	if !ok {
		return time.Time{}, false
	}
	return limited.Deadline()
}

// NeedTime ends the test before it starts what go test's -timeout would not let it finish.
func NeedTime(t testing.TB, need time.Duration) {
	t.Helper()
	if end, set := deadline(t); set && time.Until(end) < need {
		t.Fatalf("not started: %v is left before go test's deadline and a journey needs %v; run with a longer -timeout, such as -timeout 90m",
			time.Until(end).Round(time.Second), need)
	}
}

// closeBeforeDeadline closes the session Config.CloseMargin before go test's -timeout.
func (s *Session) closeBeforeDeadline() {
	margin := s.config.CloseMargin
	end, set := deadline(s.t)
	if margin <= 0 || !set {
		return
	}
	done := make(chan struct{})
	timer := time.AfterFunc(time.Until(end)-margin, func() {
		defer close(done)
		s.t.Errorf("go test's -timeout is %v away: closing the session so that the data is restored; run with a longer -timeout", margin)
		s.Close()
	})
	s.t.Cleanup(func() {
		if !timer.Stop() {
			<-done
		}
	})
}
