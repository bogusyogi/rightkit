// Package legalgate passes an app's first-run agreement in a tester session, as a person would: it ticks the boxes,
// agrees and sees the gate close. Every selector comes from the caller.
//
// Accept it only where the owner allows it: the session works on a copy of the owner's data, so the owner's own
// acceptance does not change.
package legalgate

import (
	"encoding/json"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/rightctl"
)

// Gate is the CSS selectors of one agreement screen.
type Gate struct {
	// Screen is on the page as long as the agreement is.
	Screen string
	// Boxes are the choices and check boxes that must be checked, in order.
	Boxes []string
	// Agree is the button; it is enabled once every box is checked.
	Agree string
}

// tries is how often a box is clicked: a click just after the page is drawn can be lost.
const tries = 5

// Accept checks every box, agrees and returns once the gate has closed. Each wait lasts at most limit.
func Accept(t testing.TB, s *rightctl.Session, gate Gate, limit time.Duration) {
	t.Helper()
	s.Wait(gate.Agree, "present", limit)
	for _, box := range gate.Boxes {
		s.Wait(box, "present", limit)
		// Never clicked while it is checked: a second click would clear it.
		for try := 0; try < tries && !checked(t, s, box, 0); try++ {
			if _, err := s.Do("click", map[string]any{"selector": box}); err != nil {
				t.Fatalf("the agreement: %v", err)
			}
			if checked(t, s, box, 2*time.Second) {
				break
			}
		}
		s.Wait(box, "checked", limit)
	}
	s.Wait(gate.Agree, "enabled", limit)
	s.Click(gate.Agree)
	s.Wait(gate.Screen, "absent", limit)
}

// AcceptIfShown accepts the gate when it is on the page now, then clicks finish, the last step of the app's setup. It
// reports whether the gate was shown.
func AcceptIfShown(t testing.TB, s *rightctl.Session, gate Gate, finish string, limit time.Duration) bool {
	t.Helper()
	if len(s.Texts(gate.Screen)) == 0 {
		return false
	}
	Accept(t, s, gate, limit)
	s.Wait(finish, "present", limit)
	s.Click(finish)
	return true
}

// EnterMainView is the first-run path: it waits for the gate or the main view, passes the gate and the setup's finish
// step if the gate is shown, then waits for main. It reports whether the gate was shown.
func EnterMainView(t testing.TB, s *rightctl.Session, gate Gate, finish, main string, limit time.Duration) bool {
	t.Helper()
	s.WaitFor(map[string]any{
		"anyOf": []map[string]any{{"selector": gate.Agree}, {"selector": main}},
		"state": "present",
	}, limit)
	shown := AcceptIfShown(t, s, gate, finish, limit)
	s.Wait(main, "present", limit)
	return shown
}

// checked reports whether box is checked, or gets checked within limit.
func checked(t testing.TB, s *rightctl.Session, box string, limit time.Duration) bool {
	t.Helper()
	answer, err := s.Do("wait", map[string]any{"selector": box, "state": "checked", "timeoutMs": max(limit.Milliseconds(), 1)})
	if err != nil {
		t.Fatalf("the agreement: %v", err)
	}
	var reply struct {
		Matched *bool `json:"matched"`
	}
	if err := json.Unmarshal(answer, &reply); err != nil || reply.Matched == nil {
		t.Fatalf("the agreement: the answer to wait names no match: %s", answer)
	}
	return *reply.Matched
}
