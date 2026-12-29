package rightctl

import (
	"fmt"
	"os"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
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
	spoiled     bool
	baseline    bool
	blocked     bool
	observation *observation.Session
}

// NewSuite is a suite whose app is not started yet.
func NewSuite(config Config) *Suite { return &Suite{config: config} }

// Session is the suite's session for the journey t, with its own evidence folder and its own part of the logs. fresh
// says that the app was started for it, by the first journey, after a failed one or after one that closed the session.
func (u *Suite) Session(t testing.TB, journey string) (s *Session, fresh bool) {
	t.Helper()
	if u.blocked {
		t.Fatal("BLOCKED: the previous session has no verified baseline or cleanup")
	}
	s = begin(t, u.config, journey)
	s.suite = u
	u.baseline = false
	t.Cleanup(func() {
		if u.observation != nil && !u.baseline {
			u.blocked = true
			t.Errorf("the journey did not verify its baseline")
		}
		u.spoiled = u.spoiled || t.Failed() || t.Skipped()
	})
	if u.last == nil || !u.last.open {
		u.last, u.spoiled = s, false
		if err := s.launch(); err != nil {
			if s.open {
				s.Close()
			}
			t.Fatal(err)
		}
		if u.observation != nil {
			if u.observation.AppPID != 0 {
				u.blocked = true
				t.Fatal("session closed before the end of its batch")
			}
			u.observation.AppPID = s.pid
		}
		s.closeBeforeDeadline()
		return s, true
	}
	// The earlier journey's proofs and its session end here.
	u.last.Revoke()
	u.last.open = false
	s.open, s.log = true, u.last.log
	s.before, s.observed, s.pid = u.last.before, u.last.observed, u.last.pid
	u.last = s
	if written, err := os.Stat(s.log); err == nil {
		s.logFrom = written.Size()
	}
	s.closeBeforeDeadline()
	if u.spoiled || u.observation != nil && u.observation.Reset == "restart" {
		u.spoiled = false
		if _, err := qa(s.config, "restart", nil, nil); err != nil {
			u.blocked = true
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
	file := os.Getenv(observation.FileEnv)
	if file != "" {
		if err := u.supervise(file); err != nil {
			fmt.Fprintln(os.Stderr, err)
			return 1
		}
	}
	code := m.Run()
	if err := u.Close(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		return max(code, 1)
	}
	if u.observation != nil {
		if err := u.complete(file); err != nil {
			fmt.Fprintln(os.Stderr, err)
			return max(code, 1)
		}
	}
	return code
}
