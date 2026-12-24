package dictation

import (
	"encoding/json"
	"fmt"
	"runtime"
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
