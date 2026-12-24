package appdriver

import (
	"time"

	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// Switch is a toggle on a tab of a settings page, read by its aria-checked.
type Switch struct {
	// Nav opens the settings page, Tab its tab and Selector is the toggle.
	Nav, Tab, Selector string
	// What names the toggle in failures.
	What   string
	Within time.Duration
}

// Open brings the toggle on screen.
func (w Switch) Open(s Screen) {
	s.Click(w.Nav)
	s.Wait(w.Tab, "present", w.Within)
	s.Click(w.Tab)
	s.Wait(w.Selector, "present", w.Within)
}

// Read is the toggle's aria-checked, "true" or "false"; it fails the test on any other value, or none.
func (w Switch) Read(t owner.TB, s Doer) string {
	t.Helper()
	checked, err := Attribute(s, w.Selector, "aria-checked")
	if err != nil {
		t.Fatalf("the %s: %v", w.What, err)
	}
	if checked != "true" && checked != "false" {
		t.Fatalf("the %s has aria-checked %q", w.What, checked)
	}
	return checked
}

// Wait waits until the toggle reads on.
func (w Switch) Wait(s Screen, on bool) {
	want := "false"
	if on {
		want = "true"
	}
	s.WaitFor(owner.WaitAttribute(owner.Css(w.Selector), "aria-checked", want).Params(""), w.Within)
}
