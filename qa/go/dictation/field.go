package dictation

import (
	"context"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
	"github.com/bogusyogi/rightkit/qa/go/desktopinput"
	"github.com/bogusyogi/rightkit/qa/go/eventlog"
	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

const (
	deliveryWait = 90 * time.Second
	pasteWait    = 10 * time.Second
	targetLife   = 30 * time.Minute
	playLimit    = 2 * time.Minute
	quietFor     = 5 * time.Second
	unsavedQuiet = 30 * time.Second
	cancelWait   = 5 * time.Second
	cancelSettle = 10 * time.Second
)

// App is one running app as a dictation needs it.
type App struct {
	// Log is the app's event log.
	Log string
	// Cancel runs the app's own cancel-dictation action.
	Cancel func(within time.Duration) error
	// Restart starts the app again, after a dictation that had to be aborted.
	Restart func()
	// History takes the row each recording made; nil when none is tracked.
	History *History
}

func (a App) since(t owner.TB, mark int64) string {
	t.Helper()
	text, err := eventlog.Since(a.Log, mark)
	if err != nil {
		t.Fatalf("the app's event log: %v", err)
	}
	return text
}

func (a App) mark(t owner.TB) int64 {
	t.Helper()
	mark, err := eventlog.Len(a.Log)
	if err != nil {
		t.Fatalf("the app's event log: %v", err)
	}
	return mark
}

// abort cancels what may still be recording, takes its history row and restarts the app.
func (a App) abort(t owner.TB, mark int64) {
	t.Helper()
	if err := a.Cancel(cancelWait); err != nil {
		t.Logf("the cancel of the dictation was not confirmed: %v", err)
	}
	for started := time.Now(); time.Since(started) < cancelSettle; time.Sleep(250 * time.Millisecond) {
		log, err := eventlog.Since(a.Log, mark)
		if err != nil {
			continue
		}
		if recordingEnded(log) && !PillBusy(log) {
			break
		}
	}
	a.History.Claim(t, mark)
	a.Restart()
}

// Field is the paste target of one dictation under its focus watch.
type Field struct {
	Target *desktopinput.PasteTarget
	// Ctx ends when the target loses the keyboard focus.
	Ctx context.Context
	// Mark is the length of the app's event log when the target opened.
	Mark int64
	app  App
}

// WithPasteTarget runs body with a focused text box of its own. After body it waits until the app is
// quiet and takes the history row; a body that fails has its dictation aborted. o.Dir is set here.
func WithPasteTarget(t testing.TB, app App, o desktopinput.PasteTargetOptions, body func(Field)) {
	t.Helper()
	life, end := context.WithTimeout(context.Background(), targetLife)
	defer end()
	o.Dir = t.TempDir()
	target, err := desktopinput.OpenPasteTarget(life, o)
	if err != nil {
		t.Fatalf("open the paste target: %v", err)
	}
	defer func() {
		if err := target.Close(); err != nil {
			t.Errorf("close the paste target: %v", err)
		}
	}()
	ctx, stop := target.Watch(life)
	defer stop(nil)
	field := Field{Target: target, Ctx: ctx, Mark: app.mark(t), app: app}
	finished := false
	defer func() {
		if !finished {
			app.abort(t, field.Mark)
		}
	}()
	body(field)
	field.RequireKept(t)
	field.waitQuiet(t)
	finished = true
	app.History.Claim(t, field.Mark)
}

// RequireKept fails the test once the focus watch has ended.
func (f Field) RequireKept(t owner.TB) {
	t.Helper()
	if f.Ctx.Err() != nil {
		t.Fatalf("the watch on the paste target ended: %v", context.Cause(f.Ctx))
	}
}

// Pause waits, and fails the test at once when the focus is lost meanwhile.
func (f Field) Pause(t owner.TB, wait time.Duration) {
	t.Helper()
	select {
	case <-f.Ctx.Done():
	case <-time.After(wait):
	}
	f.RequireKept(t)
}

// WaitLog fails the test with what unless the log since Mark holds needle in time.
func (f Field) WaitLog(t owner.TB, what string, within time.Duration, needle string) {
	t.Helper()
	liveapp.WaitUntil(t, what, within, func() (struct{}, bool, error) {
		f.RequireKept(t)
		return struct{}{}, strings.Contains(f.app.since(t, f.Mark), needle), nil
	})
	f.RequireKept(t)
}

// Speak plays the recording through the speakers while the target keeps the focus.
func (f Field) Speak(t owner.TB, wav string, level float64) {
	t.Helper()
	playing, done := context.WithTimeout(f.Ctx, playLimit)
	played := desktopinput.PlayWAV(playing, wav, level)
	done()
	f.RequireKept(t)
	if played != nil {
		t.Fatalf("the voice clip %s did not play: %v", filepath.Base(wav), played)
	}
}

// WaitDelivery fails the test unless the app records a delivery since Mark.
func (f Field) WaitDelivery(t owner.TB) Delivery {
	t.Helper()
	found := waitDelivery(t, func() string {
		f.RequireKept(t)
		return f.app.since(t, f.Mark)
	}, func(wait time.Duration) { f.Pause(t, wait) })
	f.RequireKept(t)
	return found
}

func waitDelivery(t owner.TB, read func() string, pause func(time.Duration)) Delivery {
	t.Helper()
	deadline := time.Now().Add(deliveryWait)
	for {
		log := read()
		if found, ok := lastDelivery(log); ok {
			return found
		}
		if strings.Contains(log, discarded) {
			t.Fatalf("the engine discarded the recording at the stop")
		}
		if time.Now().After(deadline) {
			t.Fatalf("no delivery_recorded event within %v of the stop; events since the start: %s", deliveryWait, eventCounts(log))
		}
		pause(120 * time.Millisecond)
	}
}

// PastedText is what the text box holds once it has minWords words and word; it fails the test
// otherwise. clip names the recording in the failure.
func (f Field) PastedText(t owner.TB, clip string, minWords int, word string) string {
	t.Helper()
	waiting, stopWaiting := context.WithTimeout(f.Ctx, pasteWait)
	defer stopWaiting()
	pasted, err := f.Target.WaitText(waiting, minWords, word)
	f.RequireKept(t)
	if err != nil {
		t.Fatalf("%s: the pasted transcript in the paste target's text box: %v", clip, err)
	}
	return pasted
}

func (f Field) waitQuiet(t owner.TB) {
	t.Helper()
	deadline := time.Now().Add(deliveryWait)
	var since time.Time
	for {
		log := f.app.since(t, f.Mark)
		need := unsavedQuiet
		if recordingEnded(log) {
			need = quietFor
		}
		switch {
		case PillBusy(log):
			since = time.Time{}
		case since.IsZero():
			since = time.Now()
		case time.Since(since) >= need:
			f.RequireKept(t)
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("the dictation was still recording or processing %v after its end", deliveryWait)
		}
		f.Pause(t, 250*time.Millisecond)
	}
}

// Cancelled is one recording that is started and cancelled with the app's own actions.
type Cancelled struct {
	Start, Cancel func() error
	WAV           string
	Level         float64
	// Lead is the pause between the start of the capture and the clip.
	Lead time.Duration
	// Within bounds the wait for the start and for the sealed cancel.
	Within time.Duration
}

// RecordAndCancel records c.WAV and cancels it, and waits until the recording is sealed and kept.
// The cancel is sent also when the playback failed.
func (f Field) RecordAndCancel(t owner.TB, c Cancelled) {
	t.Helper()
	if err := f.Target.RequireFocus(); err != nil {
		t.Fatalf("before the start of the dictation: %v", err)
	}
	f.RequireKept(t)
	appdriver.Check(t, c.Start())
	liveapp.WaitUntil(t, "the app started a recording", c.Within, func() (struct{}, bool, error) {
		f.RequireKept(t)
		return struct{}{}, recordingStarted(f.app.since(t, f.Mark)), nil
	})
	f.Pause(t, c.Lead)
	playing, done := context.WithTimeout(f.Ctx, playLimit)
	played := desktopinput.PlayWAV(playing, c.WAV, c.Level)
	done()
	f.RequireKept(t)
	appdriver.Check(t, c.Cancel())
	if played != nil {
		t.Fatalf("voice playback failed: %v", played)
	}
	liveapp.WaitUntil(t, "cancel sealed the microphone recording", c.Within, func() (struct{}, bool, error) {
		f.RequireKept(t)
		return struct{}{}, cancelSealed(f.app.since(t, f.Mark)), nil
	})
}
