// Package desktopcapture holds the geometry of an app's native windows as a journey observes them:
// boxes, what the windows look like, and whether one fits or covers another. Pictures come from the
// right-ctl session.
package desktopcapture

import (
	"cmp"
	"encoding/json"
	"math"
	"slices"
	"strings"
)

// Rect is a rectangle in screen points (macOS) or logical pixels (Windows), origin top-left.
type Rect struct{ X, Y, W, H float64 }

// Layout boxes are fractional; one pixel of difference is not a layout fault.
const layoutSlack = 1.0

// Center is the centre point.
func (r Rect) Center() (float64, float64) { return r.X + r.W/2, r.Y + r.H/2 }

// JSON has no NaN: serde writes null.
func finite(v float64) any {
	if math.IsNaN(v) || math.IsInf(v, 0) {
		return nil
	}
	return v
}

// ToJSON is {x, y, w, h}.
func (r Rect) ToJSON() map[string]any {
	return map[string]any{"x": finite(r.X), "y": finite(r.Y), "w": finite(r.W), "h": finite(r.H)}
}

func number(value any) (float64, bool) {
	switch v := value.(type) {
	case float64:
		return v, true
	case int:
		return float64(v), true
	case json.Number:
		f, err := v.Float64()
		return f, err == nil
	}
	return 0, false
}

// Overlaps reports whether the two boxes cover common ground by more than the rounding slack.
func (r Rect) Overlaps(other Rect) bool {
	return r.X+layoutSlack < other.X+other.W && other.X+layoutSlack < r.X+r.W &&
		r.Y+layoutSlack < other.Y+other.H && other.Y+layoutSlack < r.Y+r.H
}

// Inside reports whether the box lies in a width by height window, within the rounding slack.
func (r Rect) Inside(width, height uint32) bool {
	return r.WithinWidth(width) && r.Y >= -layoutSlack && r.Y+r.H <= float64(height)+layoutSlack
}

// WithinWidth reports whether the box lies between the left and right edges of a width wide window.
func (r Rect) WithinWidth(width uint32) bool {
	return r.X >= -layoutSlack && r.X+r.W <= float64(width)+layoutSlack
}

// RectOrNull is {x, y, w, h}, or nil for no box.
func RectOrNull(rect *Rect) any {
	if rect == nil {
		return nil
	}
	return rect.ToJSON()
}

// Obs is one native window the app shows.
type Obs struct {
	// Label is the report key on Windows, window-<id> on macOS.
	Label string
	// ID is the CoreGraphics window number on macOS; 0 on Windows.
	ID   uint64
	Rect Rect
	// Scale is the backing scale as the app reports it (Windows); 0 on macOS.
	Scale float64
}

// WindowRect is the box of the window label among obs.
func WindowRect(obs []Obs, label string) (Rect, bool) {
	for _, o := range obs {
		if o.Label == label {
			return o.Rect, true
		}
	}
	return Rect{}, false
}

// HasWindowSized reports whether a window label is within tolerance of size (width, height).
func HasWindowSized(obs []Obs, label string, size [2]float64, tolerance float64) bool {
	return slices.ContainsFunc(obs, func(o Obs) bool {
		return o.Label == label && math.Abs(o.Rect.W-size[0]) <= tolerance && math.Abs(o.Rect.H-size[1]) <= tolerance
	})
}

// OnlyWindowNarrow reports whether label is the only window and is at most maxWidth wide.
func OnlyWindowNarrow(obs []Obs, label string, maxWidth float64) bool {
	return slices.ContainsFunc(obs, func(o Obs) bool { return o.Label == label && o.Rect.W <= maxWidth }) &&
		!slices.ContainsFunc(obs, func(o Obs) bool { return o.Label != label })
}

// SigEntry is one window's label and size rounded to whole points.
type SigEntry struct {
	Label string
	W, H  int64
}

// Sig is what the windows look like for "has it changed".
type Sig []SigEntry

func rounded(v float64) int64 {
	if math.IsNaN(v) {
		return 0
	}
	return int64(math.Round(v))
}

// SigOf is Rust sig(obs): the sorted Sig of obs.
func SigOf(obs []Obs) Sig {
	out := Sig{}
	for _, o := range obs {
		out = append(out, SigEntry{o.Label, rounded(o.Rect.W), rounded(o.Rect.H)})
	}
	slices.SortFunc(out, func(a, b SigEntry) int {
		return cmp.Or(strings.Compare(a.Label, b.Label), cmp.Compare(a.W, b.W), cmp.Compare(a.H, b.H))
	})
	return out
}

// FromRight is the point inset from the right edge, halfway down: a button at the end of a pill.
func (r Rect) FromRight(inset float64) (float64, float64) { return r.X + r.W - inset, r.Y + r.H/2 }

// FromCorner is the point inset from the right and bottom edges: a button in a card's corner.
func (r Rect) FromCorner(inset float64) (float64, float64) {
	return r.X + r.W - inset, r.Y + r.H - inset
}
