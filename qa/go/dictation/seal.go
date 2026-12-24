package dictation

import (
	"fmt"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/desktopinput"
	"github.com/bogusyogi/rightkit/qa/go/eventlog"
	"github.com/bogusyogi/rightkit/qa/go/journeys"
)

const captureSeal = `"event":"capture_seal`

// Seal is what a log says of the sealing of a recording at its stop.
type Seal struct {
	Events                 int
	Discarded, Unconfirmed bool
}

// ReadSeal reads the seal events of log.
func ReadSeal(log string) Seal {
	var seals []string
	for _, line := range strings.Split(log, "\n") {
		if strings.Contains(line, captureSeal) {
			seals = append(seals, line)
		}
	}
	seal := strings.Join(seals, "\n")
	return Seal{
		Events:      len(seals),
		Discarded:   strings.Contains(log, discarded) || strings.Contains(log, "capture seal rejected"),
		Unconfirmed: strings.Contains(seal, "status=unconfirmed") || strings.Contains(seal, "capture_seal_unconfirmed"),
	}
}

// SealRun is one recording, started and stopped by the global hotkey, that only has to seal. No words are expected. A
// discarded or unconfirmed recording always fails the test.
type SealRun struct {
	// OptIn is the environment variable that must be 1 for the recording to run; without it the test is skipped as
	// BLOCKED.
	OptIn string
	// Chord is the dictation hotkey and Hold how long it is held down.
	Chord string
	Hold  time.Duration
	// Lead and Recording pass between the start and the stop.
	Lead, Recording time.Duration
	// Within bounds the wait for the first seal event and Settle is left for the outcome after it.
	Within, Settle time.Duration
	Target         desktopinput.PasteTargetOptions
	Note           func(string)
	// Judge, when set, adds the host's own verdicts on what the log says, once the seal has passed and while the paste
	// target is still open: a failure in it aborts the dictation.
	Judge func(Seal)
}

// judge fails the test on a recording that did not seal, then runs the host's own verdicts.
func (run SealRun) judge(t testing.TB, seal Seal) {
	t.Helper()
	run.Note(fmt.Sprintf("seal events %d, discarded %t, unconfirmed %t", seal.Events, seal.Discarded, seal.Unconfirmed))
	if seal.Discarded {
		t.Fatalf("the engine discarded the recording at the stop")
	}
	if seal.Unconfirmed {
		t.Fatalf("the stop was not confirmed sealed")
	}
	if run.Judge != nil {
		run.Judge(seal)
	}
}

// RecordToSeal records into a paste target and fails the test unless the recording is sealed at its stop. open gives the
// app; it runs once the hotkey is known to be good. An app that tracks no history, or whose tracker takes no further row,
// is refused before anything is recorded: the recording would stay in the user's history.
func RecordToSeal(t testing.TB, open func() App, run SealRun) {
	t.Helper()
	journeys.Gate(t, run.OptIn, "this records through the computer's global hotkey and microphone")
	keys, err := desktopinput.ParseChord(run.Chord)
	if err != nil {
		t.Fatalf("the dictation hotkey: %v", err)
	}
	app := open()
	if app.History == nil || app.History.full() {
		t.Fatalf("no history tracker can take the row of this recording, so it would stay in the user's history")
	}
	WithPasteTarget(t, app, run.Target, func(field Field) {
		press := func(what string) {
			t.Helper()
			if err := desktopinput.PressChord(field.Target, keys, run.Hold); err != nil {
				t.Fatalf("press the dictation hotkey to %s: %v", what, err)
			}
			run.Note(what + ": the global hotkey sent through the OS")
		}
		press("start")
		field.Pause(t, run.Lead)
		field.Pause(t, run.Recording)
		press("stop")

		missing := fmt.Sprintf("the stop wrote no capture_seal event within %d s", int(run.Within/time.Second))
		field.WaitLog(t, missing, run.Within, captureSeal)
		field.Pause(t, run.Settle)
		run.judge(t, ReadSeal(eventlog.From(t, app.Log, field.Mark)))
	})
}
