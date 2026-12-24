package rightctl

import (
	"testing"
	"time"
)

// A wait that ignored its timeout would let every journey pass, so the wait itself is tested.
func TestAWaitThatNeverComesTrueFails(t *testing.T) {
	calls := 0
	if err := Within("never", 200*time.Millisecond, func() bool { calls++; return false }); err == nil {
		t.Fatal("a condition that never came true was accepted")
	}
	if calls < 2 {
		t.Fatalf("the condition was read %d times, not again before the timeout", calls)
	}
	if err := Within("now", 0, func() bool { return true }); err != nil {
		t.Fatalf("a true condition was refused: %v", err)
	}
}

func TestOnlyAFinishedCleanStepPasses(t *testing.T) {
	for _, c := range []struct {
		done, bad bool
		why       any
		want      string
	}{
		{done: true, want: "pass"},
		{done: true, bad: true, want: "fail"},
		{done: false, want: "fail"},
		{why: blocked("x"), want: "blocked"},
		{why: notRun("x"), want: "not run"},
		{bad: true, why: blocked("x"), want: "fail"},
		{bad: true, why: notRun("x"), want: "fail"},
		{why: "a panic", want: "fail"},
	} {
		if got, _ := verdict(c.done, c.bad, c.why); got != c.want {
			t.Errorf("done %v bad %v why %v: %s, want %s", c.done, c.bad, c.why, got, c.want)
		}
	}
	if got, _ := journeyVerdict(true, "not proved", 0, false); got != "blocked" {
		t.Errorf("a journey without the proof is %s", got)
	}
	if got, _ := journeyVerdict(false, "", 1, false); got == "pass" {
		t.Error("a journey with a blocked step passed")
	}
}

func TestAPointOutsideTheAreaIsScrolledTo(t *testing.T) {
	if d := scrollDelta(300, 100, 500); d != 0 {
		t.Errorf("a visible point is scrolled by %v", d)
	}
	if d := scrollDelta(900, 100, 500); d != 600 {
		t.Errorf("below: %v", d)
	}
	if d := scrollDelta(50, 100, 500); d != -250 {
		t.Errorf("above: %v", d)
	}
}

func TestOnlyTheSwitchSetToOneStartsAJourney(t *testing.T) {
	set := map[string]string{"EXE": "app"}
	get := func(name string) string { return set[name] }
	for _, value := range []string{"", "0", "true"} {
		set["RUN"] = value
		if NotAsked(get, "RUN", "EXE") == "" {
			t.Errorf("RUN=%q starts a journey", value)
		}
	}
	set["RUN"] = "1"
	if why := NotAsked(get, "RUN", "EXE"); why != "" {
		t.Errorf("an asked run is refused: %s", why)
	}
	delete(set, "EXE")
	if NotAsked(get, "RUN", "EXE") == "" {
		t.Error("a run without the app starts")
	}
}
