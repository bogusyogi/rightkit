package rightctl

import (
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

const onePage = `[{"ok":true,"result":{"matches":[
	{"text":" Hidden ","visible":false,"box":{"x":0,"y":0,"width":10,"height":10}},
	{"text":" First ","visible":true,"box":{"x":10,"y":20,"width":30,"height":40},"attrs":{"role":"row"},"state":{"value":"abc"}},
	{"text":"Second","visible":true,"box":{"x":0,"y":0,"width":10,"height":10}}]}}]`

func TestNthCountsOnlyVisibleMatchesThatPass(t *testing.T) {
	run, _ := play(t, answer, onePage, func(s *Session) {
		first, ok := s.Nth("li", 0, AnyText)
		if x, y := first.Box.Centre(); !ok || first.Attr("role") != "row" || x != 25 || y != 40 {
			t.Error("the first visible match is not the one with the text First")
		}
		if second, ok := s.Nth("li", 1, AnyText); !ok || second.Text != "Second" {
			t.Error("the hidden match was counted")
		}
		if _, ok := s.Nth("li", 0, func(text string) bool { return text == "Hidden" }); ok {
			t.Error("a hidden match was taken")
		}
	})
	if run.failed {
		t.Error(run.said.String())
	}
}

func TestOnlyAnErrorScreenReadsAsACrash(t *testing.T) {
	screen := func(text string) string {
		return `[{"ok":true,"result":{"matches":[{"text":"` + text + `","visible":true}]}}]`
	}
	for text, crashed := range map[string]bool{
		"Something went wrong Try again": true,
		"Something broke Try again":      true,
		"Something went wrong":           false,
		"a mail that says Try again":     false,
	} {
		run, _ := play(t, answer, screen(text), func(s *Session) {
			if got := s.Crashed("Something broke"); got != crashed {
				t.Errorf("%q read as crashed = %v", text, got)
			}
		})
		if run.failed {
			t.Error(run.said.String())
		}
	}
}

func TestARestartEndsAProof(t *testing.T) {
	run, _ := play(t, answer, `{}`, func(s *Session) {
		proof := s.Prove()
		if !proof.Holds(s) || (Proof{}).Holds(s) {
			t.Error("a fresh proof holds and the zero one does not")
		}
		s.Restart()
		if proof.Holds(s) {
			t.Error("the proof outlived the run of the app")
		}
	})
	if run.failed {
		t.Error(run.said.String())
	}
}

func TestScrollDeltaIsZeroInView(t *testing.T) {
	if scrollDelta(50, 0, 100) != 0 || scrollDelta(150, 0, 100) != 100 || scrollDelta(2, 0, 100) != -48 {
		t.Error("wrong wheel distance")
	}
}

func TestAWordToSearchForIsOneNotEveryRowHolds(t *testing.T) {
	rows := []string{"Quarterly report alpha1", "Quarterly budget"}
	if got := WordFrom(rows, rows); got != "report" {
		t.Errorf("WordFrom = %q", got)
	}
	if !slices.Equal(PlainWords("alpha1 and report"), []string{"report"}) || AllContain(nil, "report") {
		t.Error("PlainWords or AllContain")
	}
	if !SameSet(Addresses("A <a@x.test>, b@x.test"), []string{"b@x.test", "a@x.test", "a@x.test"}) {
		t.Error("Addresses or SameSet")
	}
}

func TestABlockedStepNeverPasses(t *testing.T) {
	report := &Report{}
	run := &journey{TB: t}
	report.Journey(run)
	report.Hazard = "one draft may be left"
	report.Step(run, "seen", func() {})
	report.Step(run, "held | back", func() { Block("no account") })
	for _, end := range run.atEnd {
		end()
	}
	dir := t.TempDir()
	if err := report.Write(dir); err != nil {
		t.Fatal(err)
	}
	written, err := os.ReadFile(filepath.Join(dir, "results.md"))
	if err != nil {
		t.Fatal(err)
	}
	for _, row := range []string{": seen | pass |", ": held / back | blocked | no account |", "| blocked | some steps are blocked; one draft may be left |"} {
		if !strings.Contains(string(written), row) {
			t.Errorf("no row %q in:\n%s", row, written)
		}
	}
	if state, _ := journeyVerdict(true, "not proved", 0, false); state != "blocked" {
		t.Error("a failed proof is a failure, not blocked")
	}
}

func TestAStepWithTheSwitchOffDoesNotRun(t *testing.T) {
	t.Setenv("RIGHTCTL_TEST_SWITCH", "")
	ran := false
	t.Run("step", func(t *testing.T) {
		(&Report{Switch: "RIGHTCTL_TEST_SWITCH"}).Step(t, "acts", func() { ran = true })
	})
	if ran {
		t.Error("the step ran with the switch off")
	}
}

func TestAJourneyRunsOnlyWhenAsked(t *testing.T) {
	env := map[string]string{"RUN": "1", "EXE": "/x"}
	get := func(name string) string { return env[name] }
	if NotAsked(get, "RUN", "EXE") != "" || NotAsked(get, "RUN", "OUT") != "set OUT" || NotAsked(get, "OTHER") == "" {
		t.Error("NotAsked")
	}
}
