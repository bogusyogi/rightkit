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
type KilledRestore[S any, D interface{ Changed(D) []string }] struct {
	// OptIn is the environment variable that must be 1 for the journey to run, and Why what it does that needs that.
	OptIn, Why string
	Run        KilledRun
	// Arm runs in the parent once it is opted in: it returns what closes the killed session and how the data is read.
	Arm func() (Config, func() (D, error))
	// Change runs in the child: it opens a session, changes something and returns what must come back.
	Change func() S
	// Check runs in the parent after the restore: it opens a session, checks the state and closes it.
	Check func(S)
}

// Test runs the journey.
func (r KilledRestore[S, D]) Test(t *testing.T) {
	t.Helper()
	if report := os.Getenv(r.Run.ReportEnv); report != "" {
		StartKilled(t, report)
		state := r.Change()
		DieWithSessionOpen(t, report, state)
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
	r.Check(state)
	if changed := before.Changed(data()); len(changed) > 0 {
		t.Errorf("the data is not as it was before the kill: %d differences, first: %s", len(changed), changed[0])
	}
}
