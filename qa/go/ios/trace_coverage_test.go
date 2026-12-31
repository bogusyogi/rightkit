package ios

import "testing"

// A later complete session covers a sameSession rule when an earlier, incomplete session
// started first.
func TestSameSessionIsCoveredByALaterCompleteSession(t *testing.T) {
	events, err := loadTraceEvents(
		`{"event":"start","session_id":"A"}`+"\n"+
			`{"event":"start","session_id":"B"}`+"\n"+
			`{"event":"succeeded","session_id":"B"}`+"\n",
		"trace.jsonl")
	if err != nil {
		t.Fatal(err)
	}
	rule := coverageRule{name: "flow", kind: "sameSession", names: []string{"start", "succeeded"}}
	if !covers(events, rule) {
		t.Fatal("session B carries start then succeeded; the surface is covered")
	}
}

// An empty "all" list is refused at parse time instead of covering every trace.
func TestEmptyAllCoverageIsRefused(t *testing.T) {
	if _, err := ParseTraceSummaryConfig(parsed(t, `{"title":"T","resultEvents":["done"],"successEvent":"done","localEnginePrefixes":["local-"],"coverage":{"flow":{"all":["start"]}}}`)); err != nil {
		t.Fatalf("a non-empty all must parse: %v", err)
	}
	if _, err := ParseTraceSummaryConfig(parsed(t, `{"title":"T","resultEvents":["done"],"successEvent":"done","localEnginePrefixes":["local-"],"coverage":{"flow":{"all":[]}}}`)); err == nil {
		t.Fatal("an empty all must be refused")
	}
}
