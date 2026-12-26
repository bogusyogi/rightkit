package rightctl

// One line per journey and per step, for the person who reads the run. A blocked step is never counted as passed.

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

type (
	blocked string
	notRun  string
)

// Block ends the current step as blocked: why it cannot be observed in this run.
func Block(why string) { panic(blocked(why)) }

// NotRun ends the current step as not run: why the source says not to run it.
func NotRun(why string) { panic(notRun(why)) }

// Report collects the lines of the journeys of one test program, which run one after another. The zero Report is
// ready to use.
type Report struct {
	// Switch is the variable that must be "1" for journeys to run. When set, a Step without it is skipped and Write
	// leaves an earlier report alone.
	Switch string
	// Hazard is what a journey may leave behind outside, for the person who reads the report: it goes on the journey's
	// line and into the log. Journey clears it.
	Hazard  string
	rows    []string
	bad     bool   // the current step reported a problem and went on
	blocked int    // steps of the current journey that ended blocked
	proving string // while set, ending early means blocked, for this reason
	unasked string // why the current journey was not run
}

// Journey starts the record of t's journey; its line is written when the test ends. Call it before Open, so that it
// runs after the session is closed and sees a restore that failed.
func (r *Report) Journey(t testing.TB) {
	r.blocked, r.proving, r.Hazard, r.unasked = 0, "", "", ""
	t.Cleanup(func() {
		state, note := JourneyVerdict(t.Failed(), r.proving, r.blocked, t.Skipped())
		if state == "not run" && note == "" {
			note = r.unasked
		}
		if r.Hazard != "" {
			note += "; " + r.Hazard
			t.Logf("%s", r.Hazard)
		}
		r.record(t.Name(), state, note)
	})
}

// Skip ends t's journey as not run, with why on its line.
func (r *Report) Skip(t testing.TB, why string) {
	t.Helper()
	r.unasked = why
	t.Skip("not run: " + why)
}

// Proving marks what follows as a proof the journey rests on: until done is called, a step or journey that ends early
// is blocked for why, not failed. Call done only once the proof has passed; deferring it would end the mark before
// the step is judged.
func (r *Report) Proving(why string) (done func()) {
	r.proving = why
	return func() { r.proving = "" }
}

// Problem fails the current step and lets it go on.
func (r *Report) Problem(t testing.TB, what string) {
	t.Helper()
	r.bad = true
	t.Error(what)
}

// Step runs one step of a journey and records it. A fatal failure ends the journey: what follows would be judged on
// a wrong screen.
func (r *Report) Step(t testing.TB, name string, run func()) {
	t.Helper()
	// A step of a journey that opens no session starts no journey either.
	if r.off() {
		t.Skip("not run: journeys run only with " + r.Switch + "=1")
		return
	}
	name = t.Name() + ": " + name
	done := false
	r.bad = false
	defer func() {
		why := recover()
		state, note := Verdict(done, r.bad, why)
		if r.proving != "" && !done {
			state, note = "blocked", r.proving
		}
		if state == "blocked" {
			r.blocked++
		}
		r.record(name, state, note)
		switch why.(type) {
		case nil:
		case blocked, notRun:
			t.Logf("%s: %s: %s", state, name, note)
		default:
			panic(why)
		}
	}()
	run()
	done = true
}

func (r *Report) off() bool { return r.Switch != "" && os.Getenv(r.Switch) != "1" }

// Write puts the lines in dir/results.md; with no lines, or with the switch off, it leaves an earlier report alone.
func (r *Report) Write(dir string) error {
	if len(r.rows) == 0 || r.off() {
		return nil
	}
	text := "| step | result | note |\n|---|---|---|\n" + strings.Join(r.rows, "\n") + "\n"
	return os.WriteFile(filepath.Join(dir, "results.md"), []byte(text), 0o600)
}

func (r *Report) record(name, state, note string) {
	// A table row is one line, and | separates its cells.
	clean := strings.NewReplacer("|", "/", "\r", " ", "\n", " ")
	r.rows = append(r.rows, fmt.Sprintf("| %s | %s | %s |", clean.Replace(name), state, clean.Replace(note)))
}

// Verdict is a step's line: why is what the step panicked with, done whether it reached its end.
func Verdict(done, bad bool, why any) (state, note string) {
	// A reported problem stays a failure, however the step ended.
	if bad {
		return "fail", "see the test output and the last screenshot"
	}
	switch w := why.(type) {
	case blocked:
		return "blocked", string(w)
	case notRun:
		return "not run", string(w)
	case nil:
		if done {
			return "pass", ""
		}
		return "fail", "see the test output and the last screenshot"
	default:
		return "fail", "the journey itself failed"
	}
}

// JourneyVerdict is a journey's line: unproved is why its proof failed, blockedSteps how many steps ended blocked.
func JourneyVerdict(failed bool, unproved string, blockedSteps int, skipped bool) (state, note string) {
	switch {
	// First: a proof that fails ends the test with Fatal, and the journey is still only blocked.
	case unproved != "":
		return "blocked", unproved
	case failed:
		return "fail", "see the steps and the test output"
	case blockedSteps > 0:
		return "blocked", "some steps are blocked"
	case skipped:
		return "not run", ""
	}
	return "pass", ""
}

// NotAsked says what a run of the journeys lacks: the explicit switch first, then the variables it needs; "" for
// nothing.
func NotAsked(getenv func(string) string, switchVar string, need ...string) string {
	if getenv(switchVar) != "1" {
		return "journeys run only with " + switchVar + "=1"
	}
	for _, name := range need {
		if getenv(name) == "" {
			return "set " + name
		}
	}
	return ""
}
