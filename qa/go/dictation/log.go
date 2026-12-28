// Package dictation drives one dictation of a RightKit dictation app from outside: the text box that
// takes the paste, the wait for the delivery and for quiet, the abort of a run that failed, the press
// events of a push-to-talk key and the history rows a journey may delete. It reads the words the
// dictation runtime writes to the app's event log. Selectors, wording, clips, floors and verdicts come
// from the caller.
package dictation

import (
	"encoding/json"
	"fmt"
	"slices"
	"strings"
)

const (
	deliveryRecorded = `"event":"delivery_recorded"`
	cancelSaved      = `"event":"cancel_to_history_lifecycle"`
	discarded        = "could not be sealed"
	// pasteSent is the outcome kind of a delivery that pasted.
	pasteSent = "paste_keystroke_sent"
)

var endedMarks = []string{
	deliveryRecorded,
	cancelSaved,
	`"event":"start_cancelled"`,
	`"event":"start_cancelled_pending"`,
	`"event":"start_stopped_not_live"`,
}

// Native session_policy logs event=<state> followed by presentation metadata.
// Older hosts log the state alone.
func pillState(kind, message string) string {
	if kind == "pill_model_push" {
		for _, field := range strings.Fields(message) {
			if next, ok := strings.CutPrefix(field, "next="); ok {
				return next
			}
		}
		return ""
	}
	if kind != "pill_event" {
		return ""
	}
	if fields, ok := strings.CutPrefix(message, "event="); ok {
		state, _, _ := strings.Cut(fields, " ")
		return state
	}
	return message
}

// LastPill is the state of the last stamped pill_event in log; empty when there is none.
func LastPill(log string) string {
	state := ""
	for _, line := range strings.Split(log, "\n") {
		var event struct {
			Event   string  `json:"event"`
			Ts      *uint64 `json:"ts_ms"`
			Message *string `json:"message"`
		}
		if json.Unmarshal([]byte(line), &event) == nil && event.Ts != nil && event.Message != nil {
			if next := pillState(event.Event, *event.Message); next != "" {
				state = next
			}
		}
	}
	return state
}

// PillBusy says whether the last pill state is recording or processing.
func PillBusy(log string) bool {
	state := LastPill(log)
	return state == "recording" || state == "processing"
}

func recordingStarted(log string) bool {
	for _, line := range strings.Split(log, "\n") {
		var event struct {
			Event   string `json:"event"`
			Message string `json:"message"`
		}
		if json.Unmarshal([]byte(line), &event) == nil && pillState(event.Event, event.Message) == "recording" {
			return true
		}
	}
	return false
}

func recordingEnded(log string) bool {
	return slices.ContainsFunc(endedMarks, func(mark string) bool { return strings.Contains(log, mark) })
}

func cancelSealed(log string) bool {
	sealed := slices.ContainsFunc(strings.Split(log, "\n"), func(line string) bool {
		return strings.Contains(line, `"event":"capture_seal"`) && strings.Contains(line, "status=sealed")
	})
	return sealed && strings.Contains(log, cancelSaved)
}

// Delivery is what a delivery_recorded event says.
type Delivery struct {
	Words int
	// Method is the JSON value as the log holds it.
	Method      string
	Outcome     string
	RecordingMs int64
}

func lastDelivery(log string) (Delivery, bool) {
	lines := strings.Split(log, "\n")
	for i := len(lines) - 1; i >= 0; i-- {
		if !strings.Contains(lines[i], deliveryRecorded) {
			continue
		}
		var event struct {
			DeliveredWords uint64          `json:"delivered_words"`
			Method         json.RawMessage `json:"method"`
			RecordingMs    float64         `json:"recording_ms"`
			Outcome        struct {
				Kind string `json:"kind"`
			} `json:"outcome"`
		}
		if json.Unmarshal([]byte(lines[i]), &event) != nil {
			continue
		}
		return Delivery{
			Words:       int(event.DeliveredWords),
			Method:      string(event.Method),
			Outcome:     event.Outcome.Kind,
			RecordingMs: int64(event.RecordingMs),
		}, true
	}
	return Delivery{}, false
}

// eventCounts names the events of log with their word and length figures, never their text.
func eventCounts(log string) string {
	var seen []string
	for _, line := range strings.Split(log, "\n") {
		if strings.Contains(line, `"event":"sidecar_stderr"`) {
			continue
		}
		var event struct {
			Event       string          `json:"event"`
			TextWords   json.RawMessage `json:"text_words"`
			RecordingMs json.RawMessage `json:"recording_ms"`
		}
		if json.Unmarshal([]byte(line), &event) == nil {
			seen = append(seen, fmt.Sprintf("%s words=%s ms=%s", event.Event, event.TextWords, event.RecordingMs))
		}
	}
	return strings.Join(seen, "; ")
}
