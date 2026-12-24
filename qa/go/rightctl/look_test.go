package rightctl

import (
	"strings"
	"testing"
)

func TestOnlyLookingOrdersPassAsReading(t *testing.T) {
	for _, m := range []string{"click", "type", "key", "wheel", "drag", "drop_file"} {
		if Reads(m) {
			t.Errorf("%s passes as a reading order", m)
		}
	}
	if !Reads("dom") {
		t.Error("dom is refused")
	}
}

func TestLookSendsNoOrderThatActs(t *testing.T) {
	run, _ := play(t, answer, `{}`, func(s *Session) {
		s.Look("click", map[string]any{"selector": "button"}, nil)
	})
	if !run.failed || !strings.Contains(run.said.String(), "not a reading order") {
		t.Error(run.said.String())
	}
}

func TestSearchResultsAreNeitherEmptyNorUnfiltered(t *testing.T) {
	rows := []string{"Invoice March", "Holiday plans"}
	if AllContain(nil, "invoice") || AllContain(rows, "invoice") {
		t.Error("an empty or unfiltered list was accepted as search results")
	}
	if !AllContain(rows[:1], "invoice") {
		t.Error("a matching row was refused")
	}
	if w := WordFrom(rows, rows); w != "Invoice" {
		t.Errorf("word %q", w)
	}
	if w := WordFrom([]string{"Invoice", "Invoice"}, []string{"Invoice", "Invoice"}); w != "" {
		t.Errorf("a word every row holds was chosen: %q", w)
	}
}

func TestAMissingRecipientIsNotTheSameSet(t *testing.T) {
	if SameSet([]string{"a"}, []string{"a", "b"}) {
		t.Error("a missing recipient was accepted")
	}
	if !SameSet([]string{"b", "a", "a"}, []string{"a", "b"}) {
		t.Error("the same recipients were refused")
	}
}
