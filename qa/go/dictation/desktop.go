package dictation

import (
	"context"
	"encoding/json"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
	"github.com/bogusyogi/rightkit/qa/go/desktopinput"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

const desktopLife = 5 * time.Minute

// CompanionWatch is what appdriver.WatchCompanionWindow samples after the stop.
type CompanionWatch struct {
	Primary, Companion        string
	AfterFirst, GiveUp, Every time.Duration
}

// IntoDesktopRun is one dictation by global hotkey with the desktop focused, so the paste fails.
type IntoDesktopRun struct {
	Keys       []desktopinput.Key
	Hold       time.Duration
	WAV        string
	Level      float64
	Lead, Tail time.Duration
	Watch      CompanionWatch
	Note       func(string)
	// Sampled gets the samples before the wait for the delivery, so they can be kept if it fails.
	Sampled func([]appdriver.PairSample)
}

// focusGuard sends no order once the desktop has lost the focus.
type focusGuard struct {
	doer appdriver.Doer
	lost context.Context
}

func (g focusGuard) Do(method string, params map[string]any) (json.RawMessage, error) {
	if cause := context.Cause(g.lost); cause != nil {
		return nil, cause
	}
	return g.doer.Do(method, params)
}

// IntoDesktop dictates into the desktop and samples both windows from the stop on. A run that fails
// before the delivery is aborted.
func IntoDesktop(t owner.TB, app App, doer appdriver.Doer, run IntoDesktopRun) ([]appdriver.PairSample, Delivery) {
	t.Helper()
	life, end := context.WithTimeout(context.Background(), desktopLife)
	defer end()
	desktop, err := desktopinput.ShowDesktop(life)
	if err != nil {
		t.Fatalf("show the desktop: %v", err)
	}
	defer func() {
		if err := desktop.Close(); err != nil {
			t.Errorf("bring the earlier window back: %v", err)
		}
	}()
	run.Note("foreground: the desktop, which is not a text input")

	mark := app.mark(t)
	delivered := false
	defer func() {
		if !delivered {
			app.abort(t, mark)
		}
	}()

	press := func(what string) {
		t.Helper()
		if err := desktop.PressChord(run.Keys, run.Hold); err != nil {
			t.Fatalf("press the dictation hotkey to %s: %v", what, err)
		}
		run.Note(what + ": the global hotkey sent through the OS")
	}
	press("start")

	lost, endWatch := desktop.Watch(life)
	defer endWatch(nil)
	requireKept := func() {
		t.Helper()
		if cause := context.Cause(lost); cause != nil {
			t.Fatalf("the desktop lost the keyboard focus before the delivery was recorded: %v", cause)
		}
	}
	pause := func(wait time.Duration) {
		t.Helper()
		select {
		case <-lost.Done():
			requireKept()
		case <-time.After(wait):
		}
	}

	pause(run.Lead)
	played := desktopinput.PlayWAV(lost, run.WAV, run.Level)
	requireKept()
	if played != nil {
		t.Fatalf("the voice clip did not play: %v", played)
	}
	pause(run.Tail)
	press("stop")

	samples, err := appdriver.WatchCompanionWindow(focusGuard{doer, lost}, run.Watch.Primary, run.Watch.Companion,
		run.Watch.AfterFirst, run.Watch.GiveUp, run.Watch.Every)
	requireKept()
	if err != nil {
		t.Fatalf("sample the two windows: %v", err)
	}
	run.Sampled(samples)

	found := waitDelivery(t, func() string {
		requireKept()
		return app.since(t, mark)
	}, pause)
	endWatch(nil)
	delivered = true
	app.History.Claim(t, mark)
	return samples, found
}
