package rightctl

// Reading the page: what a selector matches, waiting on what is read, and the app's error screen.

import (
	"fmt"
	"runtime"
	"slices"
	"strings"
	"time"
)

// Box is where an element is in the window.
type Box struct{ X, Y, Width, Height float64 }

// Centre is the middle of the box.
func (b Box) Centre() (float64, float64) { return b.X + b.Width/2, b.Y + b.Height/2 }

// Match is one element the page shows.
type Match struct {
	Text    string            `json:"text"`
	Attrs   map[string]any    `json:"attrs"`
	Style   map[string]string `json:"style"`
	Visible bool              `json:"visible"`
	Box     Box               `json:"box"`
	State   struct {
		Value    *string `json:"value"`
		Disabled bool    `json:"disabled"`
		Focused  bool    `json:"focused"`
	} `json:"state"`
}

// Attr is the element's attribute name, "" when it has none.
func (m Match) Attr(name string) string {
	s, _ := m.Attrs[name].(string)
	return s
}

// Dom is what selector matches; styles names computed properties to read as well.
func (s *Session) Dom(selector string, styles ...string) []Match {
	s.t.Helper()
	params := map[string]any{"selector": selector, "all": true}
	if len(styles) > 0 {
		params["styles"] = styles
	}
	var reply struct {
		Matches *[]Match `json:"matches"`
	}
	s.order("dom", params, &reply)
	if reply.Matches == nil {
		s.t.Fatalf("dom %s: the answer names no matches", s.named(selector))
		return nil
	}
	return *reply.Matches
}

// Value is what the first field selector matches holds. ok is false when there is no such field. To wait for a value,
// use WaitValue.
func (s *Session) Value(selector string) (value string, ok bool) {
	s.t.Helper()
	m := s.Dom(selector)
	if len(m) == 0 || m[0].State.Value == nil {
		return "", false
	}
	return *m[0].State.Value, true
}

// AnyText passes every element.
func AnyText(string) bool { return true }

// Nth is the n-th (from 0) visible match of selector whose trimmed text passes ok.
func (s *Session) Nth(selector string, n int, ok func(string) bool) (Match, bool) {
	s.t.Helper()
	for _, m := range s.Dom(selector) {
		if !m.Visible || m.Box.Width == 0 || m.Box.Height == 0 || !ok(strings.TrimSpace(m.Text)) {
			continue
		}
		if n == 0 {
			return m, true
		}
		n--
	}
	return Match{}, false
}

// Within polls done until it is true, or returns an error once limit has passed. what goes into the error, so it
// holds nothing the page showed.
func Within(what string, limit time.Duration, done func() bool) error {
	for end := time.Now().Add(limit); ; time.Sleep(150 * time.Millisecond) {
		if done() {
			return nil
		}
		if time.Now().After(end) {
			return fmt.Errorf("not within %s: %s", limit, what)
		}
	}
}

// Until waits for a condition that WaitFor cannot say; the journey fails when it does not come true.
func (s *Session) Until(what string, limit time.Duration, done func() bool) {
	s.t.Helper()
	if err := Within(what, limit, done); err != nil {
		if !s.noPicture {
			s.Screenshot("timed-out")
		}
		s.t.Fatal(err)
	}
}

// Steady waits until what is read stays the same for a second, and returns it. A list that is still loading or
// re-sorting is not judged.
func (s *Session) Steady(what string, read func() []string) []string {
	s.t.Helper()
	var last []string
	var since time.Time
	s.Until(what+" settles", 2*time.Minute, func() bool {
		got := read()
		if since.IsZero() || !slices.Equal(got, last) {
			last, since = got, time.Now()
		}
		return time.Since(since) >= time.Second
	})
	return last
}

// shellCrash is the heading of @rightkit/react-shell's fallback for a render failure.
const shellCrash = "Something went wrong"

// Crashed reports whether an error screen is shown: a visible alert that starts with the shell's heading, or one of
// the app's own headings, and offers "Try again". Ordinary text on the page cannot make it true.
func (s *Session) Crashed(headings ...string) bool {
	s.t.Helper()
	headings = append([]string{shellCrash}, headings...)
	for _, m := range s.Dom(`[role="alert"]`) {
		text := strings.TrimSpace(m.Text)
		if m.Visible && strings.Contains(text, "Try again") &&
			slices.ContainsFunc(headings, func(h string) bool { return strings.HasPrefix(text, h) }) {
			return true
		}
	}
	return false
}

// NoCrash fails the journey when an error screen is shown.
func (s *Session) NoCrash(headings ...string) {
	s.t.Helper()
	if s.Crashed(headings...) {
		s.Screenshot("crash")
		s.t.Fatal("the app shows its error screen")
	}
}

// Chord is the platform's command key with key; the service knows cmd and ctrl by name only.
func Chord(key string) string {
	if runtime.GOOS == "darwin" {
		return "cmd+" + key
	}
	return "ctrl+" + key
}
