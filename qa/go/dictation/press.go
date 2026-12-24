package dictation

import (
	"encoding/json"
	"fmt"
	"slices"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
	"github.com/bogusyogi/rightkit/qa/go/desktopinput"
	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// A push-to-talk press is over once one of these is in the log.
var pressEndEvents = []string{
	"delivery_recorded",
	"ui_delivery_recorded",
	"recording_stop",
	"start_stopped_not_live",
	"start_cancelled",
	"start_cancelled_pending",
	"recording_cancel_hook",
}

var pressShownEvents = []string{
	"pill_event",
	"start_dictation_invoked",
	"start_dictation_immediate_pill",
	"start_stop_deferred",
}

// Event is one stamped line of the event log; Pill is the message of a pill_event.
type Event struct {
	Name string
	Ts   uint64
	Pill string
}

// Events are the stamped, named lines of log.
func Events(log string) []Event {
	var out []Event
	for _, line := range strings.Split(log, "\n") {
		var event struct {
			Event   string  `json:"event"`
			Ts      *uint64 `json:"ts_ms"`
			Message any     `json:"message"`
		}
		if json.Unmarshal([]byte(line), &event) != nil || event.Event == "" || event.Ts == nil {
			continue
		}
		found := Event{Name: event.Event, Ts: *event.Ts}
		if message, ok := event.Message.(string); ok && event.Event == "pill_event" {
			found.Pill = message
		}
		out = append(out, found)
	}
	return out
}

// Describe is the events that tell the course of a press, on one line.
func Describe(all []Event) string {
	var parts []string
	for _, event := range all {
		switch {
		case !slices.Contains(pressEndEvents, event.Name) && !slices.Contains(pressShownEvents, event.Name):
		case event.Pill != "":
			parts = append(parts, fmt.Sprintf("pill_event:%s@%d", event.Pill, event.Ts))
		default:
			parts = append(parts, fmt.Sprintf("%s@%d", event.Name, event.Ts))
		}
	}
	return strings.Join(parts, " | ")
}

// PressEnded says whether the press is over.
func PressEnded(all []Event) bool {
	return slices.ContainsFunc(all, func(event Event) bool { return slices.Contains(pressEndEvents, event.Name) })
}

// WaitPillCalm fails the test with what unless, in time, the log's last pill state is not busy and the
// window does not mention recording. read is the log of this run.
func WaitPillCalm(t owner.TB, s appdriver.Doer, window, what string, within time.Duration, read func() (string, error)) {
	t.Helper()
	liveapp.WaitUntil(t, what, within, func() (struct{}, bool, error) {
		log, err := read()
		if err != nil {
			return struct{}{}, false, err
		}
		if PillBusy(log) {
			return struct{}{}, false, nil
		}
		recording, err := appdriver.WindowMentions(s, window, "recording")
		return struct{}{}, err == nil && !recording, err
	})
}

const heldPoll = 50 * time.Millisecond

// Held is one hold of a push-to-talk key.
type Held struct {
	Key desktopinput.Key
	// Name is what notes and failures call the key.
	Name string
	For  time.Duration
	// Window is the app window that shows the pill.
	Window string
	// Log is what the event log gained since the app's launch.
	Log  func() (string, error)
	Note func(string)
	// Calm bounds the wait for an idle app before the press and End the wait for the press to be
	// over. From IdleFrom after the key-up the app is watched for IdleFor for a recording left on.
	Calm, End, IdleFrom, IdleFor time.Duration
}

func recordingLeftOn(log string) bool { return LastPill(log) == "recording" }

// Hold presses the key of h into the target and fails the test unless the press is over in time and
// leaves nothing recording.
func (f Field) Hold(t owner.TB, s appdriver.Doer, h Held) {
	t.Helper()
	WaitPillCalm(t, s, h.Window, "the pill is idle before the next press", h.Calm, h.Log)
	mark := f.app.mark(t)
	released, err := desktopinput.HoldKey(f.Target, h.Key, h.For)
	if err != nil {
		t.Fatalf("hold %s: %v", h.Name, err)
	}
	ms := h.For.Milliseconds()
	h.Note(fmt.Sprintf("%s held %d ms", h.Name, ms))

	for time.Since(released) < h.End {
		log := f.app.since(t, mark)
		if PressEnded(Events(log)) && !recordingLeftOn(log) {
			break
		}
		f.Pause(t, heldPoll)
	}
	log := f.app.since(t, mark)
	if !PressEnded(Events(log)) {
		t.Fatalf("a %d ms %s press did not end within %v of the key-up: %s", ms, h.Name, h.End, Describe(Events(log)))
	}
	if recordingLeftOn(log) {
		t.Fatalf("a %d ms %s press left the pill on recording %v after the key-up: %s", ms, h.Name, h.End, Describe(Events(log)))
	}

	if wait := h.IdleFrom - time.Since(released); wait > 0 {
		f.Pause(t, wait)
	}
	for idleUntil := time.Now().Add(h.IdleFor); time.Now().Before(idleUntil); {
		log := f.app.since(t, mark)
		mentioned := false
		if !recordingLeftOn(log) {
			mentioned, err = appdriver.WindowMentions(s, h.Window, "recording")
			appdriver.Check(t, err)
		}
		if recordingLeftOn(log) || mentioned {
			t.Fatalf("a %d ms %s press was recording %v after the key-up: %s", ms, h.Name, time.Since(released), Describe(Events(log)))
		}
		f.Pause(t, 4*heldPoll)
	}
	h.Note(fmt.Sprintf("%d ms press: %s", ms, Describe(Events(f.app.since(t, mark)))))
}
