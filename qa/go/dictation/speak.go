package dictation

import (
	"fmt"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/desktopinput"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// Dictation is one dictation started and stopped by the hotkey into a paste target.
type Dictation struct {
	// Clip names the recording in notes and failures and WAV is its file.
	Clip, WAV string
	// The pasted text holds at least WordFloor words and Word.
	Word      string
	WordFloor int
	// Chord is the dictation hotkey and Hold how long it is held down.
	Chord string
	Hold  time.Duration
	// Lead is the pause between the start and the clip, Tail between the clip and the stop.
	Lead, Tail time.Duration
	Level      float64
	Target     desktopinput.PasteTargetOptions
	Note       func(string)
	// Steps lets a journey watch the app between the steps of the dictation. With it set, Note gets the delivery only.
	Steps *Steps
}

// Steps is what a journey does between the steps of one dictation; each is optional.
type Steps struct {
	// Press runs press, the hotkey that does what ("start" or "stop"), so the journey can record around it.
	Press func(what string, press func() error)
	// Started runs after the start and Stopped after the stop. Delivered runs once the delivery is recorded, before it is
	// judged, and Pasted once the pasted text passed.
	Started, Stopped, Delivered, Pasted func()
}

func step(run func()) {
	if run != nil {
		run()
	}
}

// Dictated is what one dictation delivered and pasted.
type Dictated struct {
	Text           string
	Words          int
	DeliveredWords int
	Method         string
	Outcome        string
	RecordingMs    int64
}

// Lead is the first n words of the pasted text.
func (r Dictated) Lead(n int) string {
	words := strings.Fields(r.Text)
	return strings.Join(words[:min(n, len(words))], " ")
}

// RequireDelivered notes the delivery and fails the test unless it holds floor words of the clip and
// was pasted.
func RequireDelivered(t owner.TB, clip string, floor int, delivery Delivery, note func(string)) Dictated {
	t.Helper()
	result := Dictated{
		DeliveredWords: delivery.Words,
		Method:         delivery.Method,
		Outcome:        delivery.Outcome,
		RecordingMs:    delivery.RecordingMs,
	}
	note(fmt.Sprintf("%s: delivery words %d method %s outcome %s recording_ms %d",
		clip, result.DeliveredWords, result.Method, result.Outcome, result.RecordingMs))
	if result.DeliveredWords < floor {
		t.Fatalf("%s: the app delivered %d words; the floor is %d", clip, result.DeliveredWords, floor)
	}
	if result.Outcome != pasteSent {
		t.Fatalf("%s: the transcript was not pasted: outcome %q", clip, result.Outcome)
	}
	return result
}

// Dictate dictates the clip of d into a paste target and returns what was pasted. open gives the app,
// with its history tracked; it runs once the clip and the hotkey are known to be good.
func Dictate(t testing.TB, open func() App, d Dictation) Dictated {
	t.Helper()
	if info, err := os.Stat(d.WAV); err != nil || !info.Mode().IsRegular() {
		t.Fatalf("owner voice clip not recorded: %s", d.WAV)
	}
	keys, err := desktopinput.ParseChord(d.Chord)
	if err != nil {
		t.Fatalf("the dictation hotkey %q: %v", d.Chord, err)
	}
	app := open()
	var result Dictated
	var steps Steps
	if d.Steps != nil {
		steps = *d.Steps
	}
	WithPasteTarget(t, app, d.Target, func(field Field) {
		press := func(what string) {
			t.Helper()
			send := func() error {
				t.Helper()
				if err := desktopinput.PressChord(field.Target, keys, d.Hold); err != nil {
					t.Fatalf("%s: press the dictation hotkey to %s: %v", d.Clip, what, err)
				}
				return nil
			}
			if steps.Press != nil {
				steps.Press(what, send)
				return
			}
			_ = send() // It fails the test itself.
			if d.Steps == nil {
				d.Note(d.Clip + ": " + what)
			}
		}
		press("start")
		step(steps.Started)
		field.Pause(t, d.Lead)
		field.Speak(t, d.WAV, d.Level)
		field.Pause(t, d.Tail)
		press("stop")
		step(steps.Stopped)
		delivery := field.WaitDelivery(t)
		step(steps.Delivered)
		result = RequireDelivered(t, d.Clip, d.WordFloor, delivery, d.Note)

		result.Text = field.PastedText(t, d.Clip, d.WordFloor, d.Word)
		result.Words = len(strings.Fields(result.Text))
		if app.History != nil {
			app.History.Expect(result.Text)
		}
		if d.Steps == nil {
			d.Note(fmt.Sprintf("%s: pasted %d words", d.Clip, result.Words))
		}
		if result.Words < d.WordFloor {
			t.Fatalf("%s: the pasted text holds %d words; the floor is %d", d.Clip, result.Words, d.WordFloor)
		}
		step(steps.Pasted)
	})
	return result
}
