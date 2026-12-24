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

// SealRun is one recording, started and stopped by the global hotkey, that only has to seal. No words are expected.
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
	// Judge gets what the log says, while the paste target is still open: a failure in it aborts the dictation.
	Judge func(Seal)
}

// RecordToSeal records into a paste target and hands what the log says of the seal to run.Judge. open gives the app, with
// its history tracked; it runs once the hotkey is known to be good.
func RecordToSeal(t testing.TB, open func() App, run SealRun) {
	t.Helper()
	journeys.Gate(t, run.OptIn, "this records through the computer's global hotkey and microphone")
	keys, err := desktopinput.ParseChord(run.Chord)
	if err != nil {
		t.Fatalf("the dictation hotkey: %v", err)
	}
	app := open()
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
		run.Judge(ReadSeal(eventlog.From(t, app.Log, field.Mark)))
	})
}
