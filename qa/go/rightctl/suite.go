package rightctl

import (
	"context"
	"errors"
	"fmt"
	"os"
	"testing"
	"time"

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
// says that the app was started for it, by the first journey, or without the runner after a failed one or one that closed the session. Under the runner a batch has
// one session: Restart gives a fresh app, and a close ends the batch.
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
			// A skip or a failure is already the outcome. Only a pass would claim the baseline that nobody checked.
			if !t.Failed() && !t.Skipped() {
				t.Errorf("the journey did not verify its baseline")
			}
		}
		u.spoiled = u.spoiled || t.Failed() || t.Skipped()
	})
	// One managed session for a batch. A second would put its own close in the place of the first one's, which may have failed.
	if u.observation != nil && u.observation.AppPID != 0 && !u.last.open {
		u.blocked = true
		t.Fatal("BLOCKED: the session closed before the end of its batch")
	}
	if u.last == nil || !u.last.open {
		u.last, u.spoiled = s, false
		began := time.Now()
		err := s.launch()
		if u.observation != nil {
			u.observation.Phases.OpenMS += time.Since(began).Milliseconds()
		}
		if err != nil {
			if s.open {
				s.Close()
			}
			t.Fatal(err)
		}
		if u.observation != nil {
			u.observation.AppPID = s.pid
		}
		s.closeBeforeDeadline()
		return s, true
	}
	// The earlier journey's proofs and its session end here.
	u.last.Revoke()
	u.last.open = false
	s.open, s.log = true, u.last.log
	s.before, s.observed, s.pid, s.front = u.last.before, u.last.observed, u.last.pid, u.last.front
	u.last = s
	if written, err := os.Stat(s.log); err == nil {
		s.logFrom = written.Size()
	}
	s.closeBeforeDeadline()
	if u.spoiled || u.observation != nil && u.observation.Reset == "restart" {
		u.spoiled = false
		if err := s.restart(); err != nil {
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

// reopen has the caller start the normal product on its restored data, once a close verified the restore.
func (u *Suite) reopen() error {
	switch {
	case u.config.Isolation != nil:
		u.observation.Reopen = observation.NotRequired
		return nil
	case u.config.Reopen == nil:
		u.observation.Reopen = observation.NotChecked
		return nil
	}
	began := time.Now()
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	err := u.config.Reopen(ctx)
	u.observation.Phases.ReopenMS = time.Since(began).Milliseconds()
	u.observation.Reopen = observation.Opened
	if err != nil {
		u.observation.Reopen = observation.Unsuccessful
		return errors.New("the normal product did not reopen its data")
	}
	return nil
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
	err := u.Close()
	if u.observation != nil {
		// The record is written after a failed close too: it is what says that the restore failed and the tests did not.
		err = errors.Join(err, u.complete(file))
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return max(code, 1)
	}
	return code
}
