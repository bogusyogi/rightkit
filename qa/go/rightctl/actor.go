package rightctl

// A session that presses the app's controls only while a proof holds, for journeys against an account whose owner
// has not agreed to every change. The caller keeps its session where its journeys cannot reach it, proves what
// keeps the account safe, and hands them the proof's Actor.

import "fmt"

// Actor acts in the run of the app its proof was made in. The zero Actor, and one whose app has restarted since,
// does nothing.
type Actor struct{ proof Proof }

// Actor is the only way to make one that acts.
func (p Proof) Actor() *Actor { return &Actor{p} }

// Live reports whether the proof still holds.
func (a *Actor) Live() bool { return a != nil && a.proof.s != nil && a.proof.Holds(a.proof.s) }

// Require ends the test unless the proof holds, for a caller's own action.
func (a *Actor) Require() { a.ready() }

func (a *Actor) ready() *Session {
	const why = "there is no proof of the hold for this run of the app; nothing is done"
	if !a.Live() {
		if a == nil || a.proof.s == nil {
			panic(why)
		}
		a.proof.s.t.Helper()
		a.proof.s.t.Fatal(why)
	}
	return a.proof.s
}

// Restart quits and starts the app. The proof ends with it: prove again before acting.
func (a *Actor) Restart() { a.ready().Restart() }

func (a *Actor) Key(key string) { a.ready().Key(key) }

// Write types at the caret.
func (a *Actor) Write(text string) { a.ready().Write(text) }

// Click clicks the one element the selector names, once it shows. A failure names the selector, so it must hold
// nothing of the user's: use ClickQuietly for one that does.
func (a *Actor) Click(selector string) { a.ready().Click(selector) }

// ClickQuietly clicks the one element the selector names, without waiting for it.
func (a *Actor) ClickQuietly(selector string) { a.ready().ClickNow(selector) }

// Button clicks the button with this accessible name.
func (a *Actor) Button(label string) { a.Click(fmt.Sprintf("button[aria-label=%q]", label)) }

// Height is how much of the window the scroll container shows.
func (a *Actor) Height(container string) float64 { return a.ready().Height(container) }

// Reveal wheels container until the n-th visible match of selector is in view, and returns it.
func (a *Actor) Reveal(container, selector, what string, n int) Match {
	return a.ready().Reveal(container, selector, what, n, AnyText)
}

// Wheel scrolls at the middle of the container's visible part, or of the window for "".
func (a *Actor) Wheel(container string, dy float64) { a.ready().Wheel(container, dy) }

// ClickIn clicks the n-th visible match whose text passes, scrolling container to it first.
func (a *Actor) ClickIn(container, selector, what string, n int, ok func(string) bool) {
	a.ready().ClickIn(container, selector, what, n, ok)
}

func (a *Actor) ClickNth(selector, what string, n int, ok func(string) bool) {
	a.ClickIn("", selector, what, n, ok)
}

func (a *Actor) ClickWhere(selector, what string, ok func(string) bool) {
	a.ClickIn("", selector, what, 0, ok)
}

// TypeInto replaces what the field holds with text and waits until it is all there.
func (a *Actor) TypeInto(selector, text string) { a.ready().Retype(selector, text) }

// Drag drags from the middle of one element to the middle of another.
func (a *Actor) Drag(from, to Match) { a.ready().Drag(from, to) }

// Confirm answers the shell's confirm dialog.
func (a *Actor) Confirm() { a.ready().Confirm("Confirm") }

// ConfirmIfAsked confirms when the app asks first; answered says the change was settled without a question.
func (a *Actor) ConfirmIfAsked(answered func() bool) { a.ready().ConfirmIfAsked("Confirm", answered) }

// Answer fills the shell's prompt and accepts it.
func (a *Actor) Answer(text string) { a.ready().Answer(text, "OK") }

// CloseDialog leaves an open dialog without accepting it.
func (a *Actor) CloseDialog() { a.ready().CloseDialog() }

// ScrollRows wheels a virtual list down until the row with index want has been shown.
func (a *Actor) ScrollRows(rows string, want int, total func() int, box func() string) (last string, alike bool, deepest int) {
	return a.ready().ScrollRows(rows, want, total, box)
}

// SettingsSection opens a page of the settings list.
func (a *Actor) SettingsSection(label string) { a.ready().SettingsSection(label) }

// FocusByTab presses Tab until the keyboard focus is on a match.
func (a *Actor) FocusByTab(selector string) { a.ready().FocusByTab(selector) }

// PickByKeyboard picks value in a native select by typing its label.
func (a *Actor) PickByKeyboard(selector, label, value string) {
	a.ready().PickByKeyboard(selector, label, value)
}
