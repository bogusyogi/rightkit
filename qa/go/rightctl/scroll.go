package rightctl

// Scrolling a list to what a journey wants to see or click. A click made here goes to coordinates, which Config.Never
// does not catch.

import "time"

// area is the part of the window the scroll container shows, or the whole window for "", with its middle x.
func (s *Session) area(container string) (x, top, bottom float64) {
	s.t.Helper()
	body := s.Dom("body")
	if len(body) == 0 {
		s.t.Fatal("the page has no body")
		return 0, 0, 0
	}
	x, top, bottom = body[0].Box.Width/2, 0, body[0].Box.Height
	if container != "" {
		var m Match
		s.Until(s.named(container)+" is on screen", 30*time.Second, func() bool {
			var found bool
			m, found = s.Nth(container, 0, AnyText)
			return found
		})
		x = m.Box.X + m.Box.Width/2
		top, bottom = max(top, m.Box.Y), min(bottom, m.Box.Y+m.Box.Height)
	}
	return x, top, bottom
}

// Height is how much of the window the scroll container shows.
func (s *Session) Height(container string) float64 {
	s.t.Helper()
	_, top, bottom := s.area(container)
	return bottom - top
}

// Wheel scrolls at the middle of the container's visible part, or of the window for "".
func (s *Session) Wheel(container string, dy float64) {
	s.t.Helper()
	x, top, bottom := s.area(container)
	s.order("wheel", map[string]any{"x": x, "y": (top + bottom) / 2, "dx": 0, "dy": dy}, nil)
}

// scrollDelta is how far to wheel so that a point at height centre comes between top and bottom; 0 when it is
// already there.
func scrollDelta(centre, top, bottom float64) float64 {
	const edge = 4
	if centre >= top+edge && centre <= bottom-edge {
		return 0
	}
	return centre - (top+bottom)/2
}

// Reveal wheels container until the n-th visible match of selector whose text passes ok is in view, and returns it.
// An element that stops moving while still outside is a failure; one in the edge band at the end of the scroll is
// taken as it is. what names the element in a failure.
func (s *Session) Reveal(container, selector, what string, n int, ok func(string) bool) Match {
	s.t.Helper()
	for range 60 {
		var m Match
		s.Until(what+" is there", 30*time.Second, func() bool {
			var found bool
			m, found = s.Nth(selector, n, ok)
			return found
		})
		_, cy := m.Box.Centre()
		_, top, bottom := s.area(container)
		dy := scrollDelta(cy, top, bottom)
		if dy == 0 {
			return m
		}
		s.Wheel(container, dy)
		if Within(what+" moves into view", 5*time.Second, func() bool {
			next, found := s.Nth(selector, n, ok)
			return found && next.Box.Y != m.Box.Y
		}) != nil {
			if cy > top && cy < bottom {
				return m
			}
			break
		}
	}
	if !s.noPicture {
		s.Screenshot("timed-out")
	}
	s.t.Fatalf("%s never comes into view", what)
	return Match{}
}

// ClickIn reveals the n-th visible match whose text passes ok, then clicks its middle. Pass "" as container for the
// window.
func (s *Session) ClickIn(container, selector, what string, n int, ok func(string) bool) {
	s.t.Helper()
	x, y := s.Reveal(container, selector, what, n, ok).Box.Centre()
	s.order("click", map[string]any{"x": x, "y": y}, nil)
}
