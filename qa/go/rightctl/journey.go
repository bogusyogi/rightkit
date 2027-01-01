package rightctl

// What a journey does on a page of the suite's apps beyond one order: reading counts and texts, waiting for things to
// come and go, replacing a field, dragging, the shared shell's dialogs and settings pages, notices, long lists and the
// keyboard. The app's own selectors and words come from the caller.

import (
	"runtime"
	"slices"
	"strconv"
	"strings"
	"time"
)

// soon is how long these wait for what an action just done should show.
const soon = 30 * time.Second

// The buttons of @rightkit/react-shell's dialogs.
const dialogButtons = "[role=dialog] button, [role=alertdialog] button"

// Is passes the text that is exactly want.
func Is(want string) func(string) bool { return func(got string) bool { return got == want } }

// Starts passes a text that begins with want.
func Starts(want string) func(string) bool {
	return func(got string) bool { return strings.HasPrefix(got, want) }
}

// Count is how many elements selector matches.
func (s *Session) Count(selector string) int { s.t.Helper(); return len(s.Dom(selector)) }

// Trimmed is Texts with the space around each one cut.
func (s *Session) Trimmed(selector string) []string {
	s.t.Helper()
	out := []string{}
	for _, m := range s.Dom(selector) {
		out = append(out, strings.TrimSpace(m.Text))
	}
	return out
}

// Attrs is one attribute of every match.
func (s *Session) Attrs(selector, name string) []string {
	s.t.Helper()
	out := []string{}
	for _, m := range s.Dom(selector) {
		out = append(out, m.Attr(name))
	}
	return out
}

// Holds waits until the field holds exactly want, without ever printing either.
func (s *Session) Holds(selector, want string) {
	s.t.Helper()
	s.Until(selector+" holds the expected value", soon, func() bool {
		got, ok := s.Value(selector)
		return ok && got == want
	})
}

// See waits until a match is visible.
func (s *Session) See(selector string) {
	s.t.Helper()
	s.Until(selector+" is on screen", soon, func() bool {
		return slices.ContainsFunc(s.Dom(selector), func(m Match) bool { return m.Visible })
	})
}

// One waits for selector to match and returns the first match, so a page that is drawing again is read again
// instead of indexed.
func (s *Session) One(selector string) Match {
	s.t.Helper()
	var found []Match
	s.Until(selector+" is there", soon, func() bool {
		found = s.Dom(selector)
		return len(found) > 0
	})
	return found[0]
}

// Appears reports whether a match shows within the limit.
func (s *Session) Appears(selector string, limit time.Duration) bool {
	s.t.Helper()
	return Within(selector, limit, func() bool { return s.Count(selector) > 0 }) == nil
}

// Gone waits until nothing matches.
func (s *Session) Gone(selector string) {
	s.t.Helper()
	s.Until(selector+" is gone", soon, func() bool { return s.Count(selector) == 0 })
}

// None fails when anything matches; why begins the failure.
func (s *Session) None(selector, why string) {
	s.t.Helper()
	if n := s.Count(selector); n != 0 {
		s.t.Fatalf("%s: %d of %s", why, n, selector)
	}
}

// Some fails when nothing matches.
func (s *Session) Some(selector, why string) {
	s.t.Helper()
	if s.Count(selector) == 0 {
		s.t.Fatalf("%s: no %s", why, selector)
	}
}

// Says reports whether the page's text holds text.
func (s *Session) Says(text string) bool {
	s.t.Helper()
	return slices.ContainsFunc(s.Trimmed("body"), func(body string) bool { return strings.Contains(body, text) })
}

// WindowShown reports whether the app's window is on screen.
func (s *Session) WindowShown() bool {
	s.t.Helper()
	var reply struct {
		Visible *bool `json:"visible"`
	}
	s.order("ax", map[string]any{}, &reply)
	if reply.Visible == nil {
		s.t.Fatal("the window's visibility cannot be read")
		return false
	}
	return *reply.Visible
}

// Key presses a key or a chord, such as "enter" or Chord("a").
func (s *Session) Key(key string) {
	s.t.Helper()
	s.order("key", map[string]any{"key": key}, nil)
}

// ClipboardKey presses a chord that writes the computer's clipboard, such as Chord("c"). Save the clipboard first and put
// it back: a person may have copied something. On a Mac a plain Key refuses such a chord.
func (s *Session) ClipboardKey(key string) {
	s.t.Helper()
	s.order("key", map[string]any{"key": key, "clipboard": true}, nil)
}

// Write types at the caret.
func (s *Session) Write(text string) {
	s.t.Helper()
	s.order("type", map[string]any{"text": text}, nil)
}

// ClickNow clicks the one element selector names, without waiting for it.
func (s *Session) ClickNow(selector string) {
	s.t.Helper()
	s.order("click", map[string]any{"selector": selector}, nil)
}

// clickMiddle clicks the middle of a match, where it is now.
func (s *Session) clickMiddle(m Match) {
	s.t.Helper()
	x, y := m.Box.Centre()
	s.order("click", map[string]any{"x": x, "y": y}, nil)
}

// ClickShown waits for a visible match whose text passes ok and clicks its middle, without scrolling to it. what names
// the element in a failure.
func (s *Session) ClickShown(selector, what string, ok func(string) bool) {
	s.t.Helper()
	var found Match
	s.Until(what+" can be clicked", soon, func() bool {
		m, shown := s.Nth(selector, 0, ok)
		if shown {
			found = m
		}
		return shown
	})
	s.clickMiddle(found)
}

// Retype replaces what the field holds with text and waits until it is all there.
func (s *Session) Retype(selector, text string) {
	s.t.Helper()
	s.See(selector)
	s.ClickNow(selector)
	if old, _ := s.Value(selector); old != "" {
		// Three clicks select the whole line; an app's Edit menu, which owns the chord on macOS, is not reached by a
		// key sent to the page.
		s.order("click", map[string]any{"selector": selector, "count": 3}, nil)
		// Typing nothing would leave the selection in place.
		if text == "" {
			s.Key("backspace")
		}
	}
	if text != "" {
		s.Write(text)
	}
	s.Holds(selector, text)
}

// Drag drags from the middle of one element to the middle of another.
func (s *Session) Drag(from, to Match) {
	s.t.Helper()
	x1, y1 := from.Box.Centre()
	x2, y2 := to.Box.Centre()
	s.order("drag", map[string]any{"x1": x1, "y1": y1, "x2": x2, "y2": y2}, nil)
}

// Confirm presses the open dialog's button labelled label.
func (s *Session) Confirm(label string) {
	s.t.Helper()
	s.ClickIn("", dialogButtons, label, 0, Is(label))
}

// ConfirmIfAsked confirms when a dialog asks first; answered reports that the change was answered with no question.
func (s *Session) ConfirmIfAsked(label string, answered func() bool) {
	s.t.Helper()
	asked := func() bool {
		_, ok := s.Nth(dialogButtons, 0, Is(label))
		return ok
	}
	if Within("a question", 3*time.Second, func() bool { return asked() || answered() }) == nil && asked() {
		s.Confirm(label)
	}
}

// Answer fills the shell's prompt dialog and accepts it with the button labelled label.
func (s *Session) Answer(text, label string) {
	s.t.Helper()
	s.Retype("[role=dialog] input", text)
	s.ClickIn("", "[role=dialog] button", label, 0, Is(label))
}

// CloseDialog leaves an open dialog without accepting it.
func (s *Session) CloseDialog() {
	s.t.Helper()
	s.Key("escape")
	s.Gone("[role=dialog]")
}

// Dismiss presses the dismiss buttons until none is left and quiet reports true. what names that state in a failure.
func (s *Session) Dismiss(what string, quiet func() bool, buttons ...string) {
	s.t.Helper()
	s.Until(what, soon, func() bool {
		for _, selector := range buttons {
			if m, ok := s.Nth(selector, 0, AnyText); ok {
				s.clickMiddle(m)
				return false
			}
		}
		return quiet()
	})
}

// SettingsSection opens the page of @rightkit/settings-ui's list whose label begins with label.
func (s *Session) SettingsSection(label string) {
	s.t.Helper()
	const item = ".rk-settings__nav .rk-settings__item"
	s.ClickIn("", item, "settings section "+label, 0, Starts(label))
	s.Until("section "+label+" is open", soon, func() bool {
		got := s.Trimmed(item + ".is-active")
		return len(got) == 1 && strings.HasPrefix(got[0], label)
	})
}

// LoadedList waits until a list shows rows or its own empty text, failing on an error notice: a list that did not
// load is not an empty one. It returns how many rows there are once they stop changing.
func (s *Session) LoadedList(what, rows, hint, empty, failure string) int {
	s.t.Helper()
	s.Until(what+" load", 2*time.Minute, func() bool {
		s.None(failure, what+" do not load")
		return s.Count(rows) > 0 || slices.Contains(s.Trimmed(hint), empty)
	})
	return len(s.Steady(what, func() []string { return s.Trimmed(rows) }))
}

// ScrollRows wheels a virtual list down until the row with index want has been shown, or the last row. rows matches
// the rows, which carry data-index; total is how many the list says it has; box is the container that scrolls. Every
// index on the way is seen, and a list that stops moving before that is a failure. It returns the text of the deepest
// row, its index, and whether two rows read exactly alike.
func (s *Session) ScrollRows(rows string, want int, total func() int, box func() string) (last string, alike bool, deepest int) {
	s.t.Helper()
	at, where := map[int]string{}, map[string]int{}
	deepest = -1
	read := func() {
		for _, m := range s.Dom(rows) {
			n, err := strconv.Atoi(m.Attr("data-index"))
			if err != nil {
				s.t.Fatal("a row has no index")
			}
			text := strings.TrimSpace(m.Text)
			if other, ok := where[text]; ok && other != n {
				alike = true
			}
			at[n], where[text] = text, n
			deepest = max(deepest, n)
		}
	}
	read()
	for range 1000 {
		if deepest >= min(want, total()-1) {
			break
		}
		had := deepest
		// Less than what the list shows, so a short window skips no row.
		container := box()
		s.Wheel(container, min(600, s.Height(container)*0.75))
		s.Until("the list moves past row "+strconv.Itoa(had), 20*time.Second, func() bool { read(); return deepest > had })
	}
	if deepest < min(want, total()-1) {
		s.t.Fatalf("scrolling ended at row %d", deepest)
	}
	for n := range deepest {
		if _, ok := at[n]; !ok {
			s.t.Fatalf("row %d of %d was never shown while scrolling", n, deepest)
		}
	}
	return at[deepest], alike, deepest
}

// FocusByTab presses Tab until the keyboard focus is on a match, as a keyboard user would.
func (s *Session) FocusByTab(selector string) {
	s.t.Helper()
	for range 200 {
		// Not `:focus`, which matches nothing in a hidden window.
		if slices.ContainsFunc(s.Dom(selector), func(m Match) bool { return m.State.Focused }) {
			return
		}
		s.Key("tab")
	}
	s.t.Fatalf("Tab never reaches %s", selector)
}

// OptionKeys is what to type in a focused native select to pick the option label. On a Mac a space opens the select's menu,
// on the screen even in a hidden session, so only the first word is typed there: it must name one option.
func OptionKeys(label string) string {
	return optionKeys(label, runtime.GOOS)
}

func optionKeys(label, system string) string {
	if system == "darwin" {
		label, _, _ = strings.Cut(label, " ")
	}
	return label
}

// PickByKeyboard picks value in a native select by typing its label: the select's menu belongs to the system.
func (s *Session) PickByKeyboard(selector, label, value string) {
	s.t.Helper()
	s.FocusByTab(selector)
	s.Write(OptionKeys(label))
	s.Holds(selector, value)
}
