package rightctl

import (
	"os"
	"testing"
)

// RunEvidence is FreshEvidence under the folder the environment variable env names, or under root when it names none.
func RunEvidence(t testing.TB, env, root, journey string) string {
	t.Helper()
	if named := os.Getenv(env); named != "" {
		root = named
	}
	return FreshEvidence(t, root, journey)
}

// KilledRestore is a journey that proves the data comes back after the test program dies with its session open: one
// test that runs itself again as a child (see RunKilled). S is what the child hands to the parent and D is one reading
// of the data.
type KilledRestore[S comparable, D interface{ Changed(D) []string }] struct {
	// OptIn is the environment variable that must be 1 for the journey to run, and Why what it does that needs that.
	OptIn, Why string
	Run        KilledRun
	// Arm runs in the parent once it is opted in: it returns what closes the killed session and how the data is read.
	Arm func() (Config, func() (D, error))
	// Change runs in the child: it opens a session, changes something and returns what it read before the change, which
	// must come back, and what it reads once the change is saved. The journey fails when the two are the same.
	Change func() (was, now S)
	// Check runs in the parent after the restore: it opens a session, checks the state and closes it.
	Check func(S)
}

// child is what the killed run does: it changes something and dies with its session open.
func (r KilledRestore[S, D]) child(t testing.TB, report string) {
	t.Helper()
	StartKilled(t, report)
	was, now := r.Change()
	if was == now {
		t.Fatalf("the change is not saved, so a restore would prove nothing: it still reads %v", now)
	}
	DieWithSessionOpen(t, report, was)
}

// Test runs the journey.
func (r KilledRestore[S, D]) Test(t *testing.T) {
	t.Helper()
	if report := os.Getenv(r.Run.ReportEnv); report != "" {
		r.child(t, report)
		return
	}
	if os.Getenv(r.OptIn) != "1" {
		t.Skip("BLOCKED: " + r.Why + "; set " + r.OptIn + "=1")
	}
	config, read := r.Arm()
	data := func() D {
		t.Helper()
		found, err := read()
		if err != nil {
			t.Fatalf("%v", err)
		}
		return found
	}
	before := data()

	var state S
	RunKilled(t, config, r.Run, &state)
	if t.Failed() {
		return
	}
	r.judge(t, state, before, data)
}

// judge is what the parent does once the killed session is closed: it checks the state, then the data.
func (r KilledRestore[S, D]) judge(t testing.TB, state S, before D, data func() D) {
	t.Helper()
	r.Check(state)
	if changed := before.Changed(data()); len(changed) > 0 {
		t.Errorf("the data is not as it was before the kill: %d differences, first: %s", len(changed), changed[0])
	}
}
