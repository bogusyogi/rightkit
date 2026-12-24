package legalgate

import (
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// AcceptOwner is AcceptIfShown for a journey that drives the app through the owner door and knows the gate is coming:
// it checks every box, agrees, sees the gate close, then presses finish, the last step of the app's setup. Each wait
// lasts at most limit.
func AcceptOwner(t testing.TB, app *owner.App, gate Gate, finish string, limit time.Duration) {
	t.Helper()
	within := func(what, css string, state owner.WaitState) {
		t.Helper()
		reply, err := app.WaitFor(owner.NewWaitSpec(owner.Css(css), state).WithTimeout(limit), "")
		if err != nil {
			t.Fatalf("the agreement: %s: %v", what, err)
		}
		if !reply.Matched {
			t.Fatalf("the agreement: %s: not matched within %v", what, limit)
		}
	}
	press := func(css string) {
		t.Helper()
		if err := app.Click(owner.Css(css), owner.DefaultClickOpts(), ""); err != nil {
			t.Fatalf("the agreement: click %s: %v", css, err)
		}
	}
	within("the agree button", gate.Agree, owner.StatePresent)
	for _, box := range gate.Boxes {
		within("a box of the agreement", box, owner.StatePresent)
		// Never clicked while it is checked: a second click would clear it. A click just after the page is drawn can be
		// lost, so there are up to tries.
		for try := 0; try < tries; try++ {
			found, err := app.DomOne(owner.Css(box), "")
			if err != nil {
				t.Fatalf("the agreement: read a box: %v", err)
			}
			if found.State.Checked != nil && *found.State.Checked {
				break
			}
			press(box)
			reply, err := app.Wait(owner.NewWaitSpec(owner.Css(box), owner.StateChecked).WithTimeout(2*time.Second), "")
			if err != nil {
				t.Fatalf("the agreement: wait for a box: %v", err)
			}
			if reply.Matched {
				break
			}
		}
		within("a checked box", box, owner.StateChecked)
	}
	within("the agree button enabled", gate.Agree, owner.StateEnabled)
	press(gate.Agree)
	within("the legal gate to close", gate.Screen, owner.StateAbsent)
	within("the end of setup", finish, owner.StatePresent)
	press(finish)
}
