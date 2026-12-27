package rightctl

import (
	"fmt"
	"os"
	"testing"
)

// Suite is one session of the app that the journeys of a test program share, one after another: the owner's data is
// copied once, at the first journey, and put back once, at the end. Parallel tests cannot share it.
//
//	var suite = rightctl.NewSuite(config)
//	func TestMain(m *testing.M) { os.Exit(suite.Run(m)) }
//
// The app and its data stay as the last journey left them: the caller brings the app back to a known state.
type Suite struct {
	config Config
	last   *Session
	// spoiled: a journey failed, so the next one starts the app again.
	spoiled bool
}

// NewSuite is a suite whose app is not started yet.
func NewSuite(config Config) *Suite { return &Suite{config: config} }

// Session is the suite's session for the journey t, with its own evidence folder and its own part of the logs. fresh
// says that the app was started for it, by the first journey, after a failed one or after one that closed the session.
func (u *Suite) Session(t testing.TB, journey string) (s *Session, fresh bool) {
	t.Helper()
	s = begin(t, u.config, journey)
	t.Cleanup(func() { u.spoiled = u.spoiled || t.Failed() })
	if u.last == nil || !u.last.open {
		u.last, u.spoiled = s, false
		if err := s.launch(); err != nil {
			if s.open {
				s.Close()
			}
			t.Fatal(err)
		}
		s.closeBeforeDeadline()
		return s, true
	}
	// The earlier journey's proofs and its session end here.
	u.last.Revoke()
	u.last.open = false
	s.open, s.log = true, u.last.log
	u.last = s
	if written, err := os.Stat(s.log); err == nil {
		s.logFrom = written.Size()
	}
	s.closeBeforeDeadline()
	if u.spoiled {
		u.spoiled = false
		if _, err := qa(s.config, "restart", nil, nil); err != nil {
			s.Close()
			t.Fatalf("start the app again after a failed journey: %v", err)
		}
		return s, true
	}
	return s, false
}

// Close closes the suite's session, if one is open, and puts the owner's data back.
func (u *Suite) Close() error {
	if u.last == nil || !u.last.open {
		return nil
	}
	_, err := u.last.finish()
	return err
}

// Run runs the tests, closes the suite and returns the exit code: a failed close fails the run.
func (u *Suite) Run(m interface{ Run() int }) int {
	code := m.Run()
	if err := u.Close(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		return max(code, 1)
	}
	return code
}
