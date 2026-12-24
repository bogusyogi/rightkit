package dictation

import (
	"encoding/json"
	"fmt"
	"slices"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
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
