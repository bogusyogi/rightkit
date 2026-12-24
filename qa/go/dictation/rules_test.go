package dictation

import (
	"encoding/json"
	"fmt"
	"runtime"
	"slices"
	"strings"
	"testing"
	"time"
)

// recorder keeps what a helper told its test and ends the helper's goroutine where a test would end.
type recorder struct {
	testing.TB
	failure, skipped string
}

func (r *recorder) Helper()             {}
func (r *recorder) Log(...any)          {}
func (r *recorder) Logf(string, ...any) {}
func (r *recorder) Failed() bool        { return r.failure != "" }
func (r *recorder) Fatalf(format string, args ...any) {
	r.failure = fmt.Sprintf(format, args...)
	runtime.Goexit()
}
func (r *recorder) Skip(args ...any) {
	r.skipped = fmt.Sprint(args...)
	runtime.Goexit()
}

func record(helper func(t testing.TB)) (*recorder, bool) {
	r := &recorder{}
	done := make(chan struct{})
	returned := false
	go func() {
		defer close(done)
		helper(r)
		returned = true
	}()
	<-done
	return r, returned
}

func TestOnlyOneNewTranscriptAtTheTopIsTheAddedOne(t *testing.T) {
	before := []string{"an older one here"}
	if added, ok := addedTo(before, []string{"the new one here", "an older one here"}, 3); !ok || added != "the new one here" {
		t.Errorf("added %q %v", added, ok)
	}
	for name, after := range map[string][]string{
		"none":        {"an older one here"},
		"two":         {"the new one here", "another new one", "an older one here"},
		"at the end":  {"an older one here", "the new one here"},
		"a repeat":    {"an older one here", "an older one here"},
		"too short":   {"new", "an older one here"},
		"an old lost": {"the new one here", "something else now"},
	} {
		if added, ok := addedTo(before, after, 3); ok {
			t.Errorf("%s: %q was taken", name, added)
		}
	}
}

func TestOnlyTheNewestMayBeRemoved(t *testing.T) {
	rows := []string{"newest", "older", "oldest"}
	if !removedNewest([]string{"older", "oldest"}, rows, "older", "newest") {
		t.Error("the removal of the newest was refused")
	}
	for name, now := range map[string][]string{
		"nothing removed": rows,
		"all removed":     {},
		"another removed": {"newest", "oldest"},
		"two removed":     {"older"},
	} {
		if removedNewest(now, rows, "older", "newest") {
			t.Errorf("%s was accepted", name)
		}
	}
}

// listScreen is a history page that shows body and has rows Delete controls.
type listScreen struct {
	body string
	rows int
}

func (s listScreen) Do(_ string, params map[string]any) (json.RawMessage, error) {
	matches := []map[string]any{}
	switch params["selector"] {
	case "body":
		matches = append(matches, map[string]any{"text": s.body})
	case ".delete":
		for range s.rows {
			matches = append(matches, map[string]any{})
		}
	}
	return json.Marshal(map[string]any{"count": len(matches), "matches": matches})
}
func (listScreen) WaitFor(map[string]any, time.Duration) {}
func (listScreen) Click(string)                          {}
func (listScreen) Wait(string, string, time.Duration)    {}
func (listScreen) Screenshot(string)                     {}

func TestAListingIsJudgedByItsWordsAndRows(t *testing.T) {
	listing := Listing{
		Screen: listScreen{body: "Hello   there\nhello there", rows: 2},
		At:     HistoryPage{Nav: "#history", Within: 10 * time.Millisecond},
		Delete: ".delete",
	}
	r, returned := record(func(r testing.TB) {
		if listing.Rows(r) != 2 || listing.Listed(r, "hello there") != 2 {
			r.Fatalf("the rows or the words were miscounted")
		}
		listing.WaitOccurrences(r, "hello there", 2)
		listing.WaitRows(r, 2)
	})
	if r.failure != "" || !returned {
		t.Fatalf("a matching page: failure %q", r.failure)
	}
	for want, helper := range map[string]func(testing.TB){
		"History lists the dictated transcript": func(r testing.TB) { listing.Listed(r, "absent words") },
		"the deleted transcript leaves History": func(r testing.TB) { listing.WaitOccurrences(r, "hello there", 1) },
		"listed its transcripts again":          func(r testing.TB) { listing.WaitRows(r, 3) },
	} {
		if r, returned := record(helper); returned || !strings.Contains(r.failure, want) {
			t.Errorf("%s: failure %q, went on %v", want, r.failure, returned)
		}
	}
}

func TestASealIsReadFromTheLog(t *testing.T) {
	for log, want := range map[string]Seal{
		"": {},
		`{"event":"capture_seal","status":"confirmed"}`:                 {Events: 1},
		`{"event":"capture_seal","detail":"status=unconfirmed"}`:        {Events: 1, Unconfirmed: true},
		`{"event":"capture_seal_unconfirmed"}`:                          {Events: 1, Unconfirmed: true},
		`{"event":"other","detail":"status=unconfirmed"}`:               {},
		`{"message":"capture seal rejected"}`:                           {Discarded: true},
		"{\"message\":\"it could not be sealed\"}\n{\"event\":\"x\"}\n": {Discarded: true},
	} {
		if got := ReadSeal(log); got != want {
			t.Errorf("%s: %+v, want %+v", log, got, want)
		}
	}
}

func TestNothingIsRecordedWithoutTheOptIn(t *testing.T) {
	t.Setenv("RK_TEST_OPT_IN", "")
	opened := false
	r, returned := record(func(r testing.TB) {
		RecordToSeal(r, func() App { opened = true; return App{} }, SealRun{OptIn: "RK_TEST_OPT_IN", Chord: "Ctrl+Space"})
	})
	if returned || opened || !strings.Contains(r.skipped, "BLOCKED") || !strings.Contains(r.skipped, "RK_TEST_OPT_IN=1") {
		t.Errorf("went on %v, app opened %v, skipped %q", returned, opened, r.skipped)
	}
}

func TestNothingIsRecordedWithoutAHistoryToCleanUp(t *testing.T) {
	t.Setenv("RK_TEST_OPT_IN", "1")
	for name, app := range map[string]App{"no tracker": {}, "a tracker that takes no row": {History: &History{}}} {
		r, returned := record(func(r testing.TB) {
			RecordToSeal(r, func() App { return app }, SealRun{OptIn: "RK_TEST_OPT_IN", Chord: "Ctrl+Space"})
		})
		if returned || !strings.Contains(r.failure, "history") {
			t.Errorf("%s: went on %v, failure %q", name, returned, r.failure)
		}
	}
}

func TestAHistoryWithNoTabIsNotTracked(t *testing.T) {
	r, returned := record(func(r testing.TB) { TrackHistory(r, "no-tab", nil, HistoryPage{}, "", 1) })
	if returned || !strings.Contains(r.failure, "names no tab") {
		t.Errorf("went on %v, failure %q", returned, r.failure)
	}
}

func TestASealThatFailedCannotBePassedByTheHost(t *testing.T) {
	for want, seal := range map[string]Seal{
		"discarded the recording": {Events: 1, Discarded: true},
		"not confirmed sealed":    {Events: 1, Unconfirmed: true},
		"":                        {Events: 1},
	} {
		for name, hasJudge := range map[string]bool{"no host verdicts": false, "host verdicts": true} {
			ran := false
			run := SealRun{Note: func(string) {}}
			if hasJudge {
				run.Judge = func(Seal) { ran = true }
			}
			r, returned := record(func(r testing.TB) { run.judge(r, seal) })
			if returned != (want == "") || !strings.Contains(r.failure, want) || ran != (hasJudge && want == "") {
				t.Errorf("%q, %s: went on %v, host ran %v, failure %q", want, name, returned, ran, r.failure)
			}
		}
	}
}

// tabScreen is a history tab whose rows hold texts.
type tabScreen struct{ texts *[]string }

func (s tabScreen) Do(_ string, params map[string]any) (json.RawMessage, error) {
	matches := []map[string]any{}
	if params["selector"] == ".rows" {
		for _, text := range *s.texts {
			matches = append(matches, map[string]any{"text": text})
		}
	}
	return json.Marshal(map[string]any{"count": len(matches), "matches": matches})
}
func (tabScreen) WaitFor(map[string]any, time.Duration) {}
func (tabScreen) Click(string)                          {}
func (tabScreen) Wait(string, string, time.Duration)    {}
func (tabScreen) Screenshot(string)                     {}

func cancellations(texts *[]string) Cancellations {
	return Cancellations{
		Screen:   tabScreen{texts: texts},
		At:       HistoryPage{Rows: ".rows", Within: 10 * time.Millisecond},
		delivery: 10 * time.Millisecond,
	}
}

func TestACancelledRecordingAddsExactlyOneRow(t *testing.T) {
	for name, c := range map[string]struct {
		added []string
		want  string
	}{
		"one row":  {added: []string{"the new one here"}, want: "the new one here"},
		"no row":   {},
		"two rows": {added: []string{"the new one here", "another new one"}},
	} {
		texts := []string{"an older one here"}
		added := ""
		r, returned := record(func(r testing.TB) {
			added = cancellations(&texts).Added(r, 3, func() { texts = append(slices.Clone(c.added), texts...) })
		})
		if returned != (c.want != "") || added != c.want {
			t.Errorf("%s: went on %v, added %q, failure %q", name, returned, added, r.failure)
		}
		if c.want == "" && !strings.Contains(r.failure, "a new cancelled transcript was saved") {
			t.Errorf("%s: failure %q", name, r.failure)
		}
	}
}

func TestOnlyTheChosenTranscriptLeavesTheTab(t *testing.T) {
	rows := []string{"newest", "older", "oldest"}
	for name, c := range map[string]struct {
		now    []string
		passes bool
	}{
		"the newest gone": {now: []string{"older", "oldest"}, passes: true},
		"nothing gone":    {now: rows},
		"another gone":    {now: []string{"newest", "oldest"}},
	} {
		r, returned := record(func(r testing.TB) { cancellations(&c.now).WaitRemoved(r, rows, "older", "newest") })
		if returned != c.passes || (!c.passes && !strings.Contains(r.failure, "only the chosen transcript was removed")) {
			t.Errorf("%s: went on %v, failure %q", name, returned, r.failure)
		}
	}
}
