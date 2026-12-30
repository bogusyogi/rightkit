package rightctl

import (
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

func TestAHiddenAppThatWasInFrontFailsItsSession(t *testing.T) {
	real := frontApp
	t.Cleanup(func() { frontApp = real })
	var front atomic.Int64
	frontApp = func() int { return int(front.Load()) }
	const person, app = 7, 42

	front.Store(person)
	b := watchFront(time.Millisecond)
	if err := b.is(app); err != nil {
		t.Fatalf("the person's own app in front is no fault: %v", err)
	}
	if err := b.end(); err != nil {
		t.Fatalf("the app never came to the front: %v", err)
	}

	// In front for a moment as it starts, before right-ctl has told its process, and gone again.
	front.Store(app)
	b = watchFront(time.Hour)
	for deadline := time.Now().Add(10 * time.Second); len(b.seenNow()) == 0; time.Sleep(time.Millisecond) {
		if time.Now().After(deadline) {
			t.Fatal("nothing was looked at")
		}
	}
	front.Store(person)
	if err := b.is(app); err == nil || !strings.Contains(err.Error(), "came to the front") {
		t.Fatalf("got %v", err)
	}
	if b.end() == nil || b.end() == nil {
		t.Fatal("the end must say it too, however often it is asked")
	}

	// A look that macOS does not answer is no app.
	front.Store(0)
	b = watchFront(time.Millisecond)
	if err := b.is(0); err != nil {
		t.Fatal(err)
	}
	if err := b.end(); err != nil {
		t.Fatal(err)
	}
	var none *behind
	if none.is(app) != nil || none.end() != nil {
		t.Fatal("where nobody looks there is no fault")
	}
}

func (b *behind) seenNow() []int {
	b.mu.Lock()
	defer b.mu.Unlock()
	return append([]int(nil), b.seen...)
}

func TestTheProcessInFrontIsReadInBothForms(t *testing.T) {
	for told, want := range map[string]int{
		"\"pid\"=42\n": 42,
		"[ NULL ]  [ NULL ] \n    bundleID=[ NULL ] \n    pid = 67156 !cgsConnection !signalled type=[ NULL ]\n": 67156,
		"": 0, "\"pid\"=[ NULL ]": 0,
	} {
		if got := pidIn(told); got != want {
			t.Errorf("%q: %d, want %d", told, got, want)
		}
	}
}
