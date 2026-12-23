// Package desktopcapture is the Go form of desktop_capture.rs: native-surface capture for visual
// journeys (window discovery, stills, frame sequences, a pointer helper and PNG statistics).
//
// macOS finds overlay windows with CGWindowListCopyWindowInfo read through osascript and captures
// them with screencapture. Windows captures a fixed screen region with Graphics.CopyFromScreen in
// a hidden PowerShell. Nothing here changes the app or its data.
package desktopcapture

import (
	"cmp"
	"encoding/json"
	"fmt"
	"math"
	"slices"
	"strings"
	"time"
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

// RectFromBounds reads a box from [x, y, w, h] or from an object with x/left, y/top, w/width and
// h/height.
func RectFromBounds(bounds any) (Rect, bool) {
	if items, ok := bounds.([]any); ok {
		var n []float64
		for _, item := range items {
			if v, ok := number(item); ok {
				n = append(n, v)
			}
		}
		if len(n) < 4 {
			return Rect{}, false
		}
		return Rect{n[0], n[1], n[2], n[3]}, true
	}
	object, ok := bounds.(map[string]any)
	if !ok {
		return Rect{}, false
	}
	var out [4]float64
	for i, keys := range [4][2]string{{"x", "left"}, {"y", "top"}, {"w", "width"}, {"h", "height"}} {
		found := false
		for _, key := range keys {
			if v, ok := number(object[key]); ok {
				out[i], found = v, true
				break
			}
		}
		if !found {
			return Rect{}, false
		}
	}
	return Rect{out[0], out[1], out[2], out[3]}, true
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

// NowUnixMs is milliseconds since the Unix epoch.
func NowUnixMs() uint64 { return uint64(time.Now().UnixMilli()) }

// WindowFilter says which of an app's windows ObserveWindows keeps (macOS).
type WindowFilter struct {
	// MaxWidth and MaxHeight exclude the main window or a splash.
	MaxWidth, MaxHeight float64
	// MinBottom: a window whose bottom edge is at or above this y is in the menu bar band.
	MinBottom float64
}

// DefaultWindowFilter is 720 by 560 points and a 60 point menu bar band.
func DefaultWindowFilter() WindowFilter {
	return WindowFilter{MaxWidth: 720, MaxHeight: 560, MinBottom: 60}
}

// KeepWindow reports whether a CoreGraphics window record is an overlay filter keeps.
func KeepWindow(id uint64, alpha float64, r Rect, filter WindowFilter) bool {
	for _, v := range []float64{r.X, r.Y, r.W, r.H} {
		if math.IsNaN(v) || math.IsInf(v, 0) {
			return false
		}
	}
	return !(id == 0 || alpha <= 0 || r.W < 1 || r.H < 1 || r.W > filter.MaxWidth ||
		r.H > filter.MaxHeight || r.Y+r.H <= filter.MinBottom)
}

// ParseWindowList turns the macOS window list ([{id, alpha, x, y, w, h}, ...]) into the windows
// filter keeps.
func ParseWindowList(text string, filter WindowFilter) ([]Obs, error) {
	text = strings.TrimSpace(text)
	var list []map[string]any
	if err := json.Unmarshal([]byte(text), &list); err != nil {
		return nil, fmt.Errorf("window list is not JSON (%v): %s", err, text)
	}
	found := []Obs{}
	for _, w := range list {
		num := func(key string) float64 {
			if v, ok := number(w[key]); ok {
				return v
			}
			return math.NaN()
		}
		rect := Rect{num("x"), num("y"), num("w"), num("h")}
		alpha, ok := number(w["alpha"])
		if !ok {
			alpha = 1
		}
		var id uint64
		if v, ok := number(w["id"]); ok && v >= 0 && v == math.Trunc(v) {
			id = uint64(v)
		}
		if KeepWindow(id, alpha, rect, filter) {
			found = append(found, Obs{Label: fmt.Sprintf("window-%d", id), ID: id, Rect: rect})
		}
	}
	return found, nil
}

// Region is a fixed capture region and its backing scale.
type Region struct {
	Rect  Rect
	Scale float64
}

// FixedRegion is the region every Windows capture uses, width by height logical pixels centred on
// the overlay labelled label and ending below pixels under it, so every state is cropped
// identically. nil when idle has no such overlay.
func FixedRegion(idle []Obs, label string, width, height, below float64) *Region {
	for _, anchor := range idle {
		if anchor.Label != label {
			continue
		}
		cx, _ := anchor.Rect.Center()
		bottom := anchor.Rect.Y + anchor.Rect.H + below
		scale := 1.0
		if anchor.Scale > 0 {
			scale = anchor.Scale
		}
		return &Region{Rect{math.Max(cx-width/2, 0), math.Max(bottom-height, 0), width, height}, scale}
	}
	return nil
}
