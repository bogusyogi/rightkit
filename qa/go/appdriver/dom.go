package appdriver

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/desktopcapture"
	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// ReadText is how a journey reads the page text: BodyText, RawBodyText or its own.
type ReadText func(app *owner.App) (string, error)

// All is every element at css.
func All(app *owner.App, css string) ([]owner.DomMatch, error) {
	reply, err := app.Dom(owner.Css(css), true, "")
	if err != nil {
		return nil, fmt.Errorf("read %s: %w", css, err)
	}
	return reply.Matches, nil
}

// First is the first element at css, nil when there is none.
func First(app *owner.App, css string) (*owner.DomMatch, error) {
	reply, err := app.Dom(owner.Css(css), false, "")
	if err != nil {
		return nil, fmt.Errorf("read %s: %w", css, err)
	}
	if len(reply.Matches) == 0 {
		return nil, nil
	}
	return &reply.Matches[0], nil
}

// Count is the number of elements at locator.
func Count(app *owner.App, locator owner.Locator) (uint64, error) {
	reply, err := app.Dom(locator, false, "")
	if err != nil {
		return 0, fmt.Errorf("read %s: %w", locator.Describe(), err)
	}
	return reply.Count, nil
}

// TextOf is the whitespace-normalized text of the first element at css; nil when there is none.
func TextOf(app *owner.App, css string) (*string, error) {
	found, err := First(app, css)
	if err != nil || found == nil {
		return nil, err
	}
	text := liveapp.Norm(found.Text)
	return &text, nil
}

// BodyText is the whitespace-normalized page text; empty when there is no body.
func BodyText(app *owner.App) (string, error) {
	text, err := TextOf(app, "body")
	if err != nil || text == nil {
		return "", err
	}
	return *text, nil
}

// RawBodyText is the page text as the door reports it.
func RawBodyText(app *owner.App) (string, error) {
	body, err := app.DomOne(owner.Css("body"), "")
	if err != nil {
		return "", err
	}
	return body.Text, nil
}

// Squash removes every whitespace character.
func Squash(text string) string { return strings.Join(strings.Fields(text), "") }

// Tap clicks the element at locator.
func Tap(app *owner.App, locator owner.Locator) error {
	return Named("click "+locator.Describe(), app.Click(locator, owner.ClickOpts{}, ""))
}

// Press clicks the element at css.
func Press(app *owner.App, css string) error { return Tap(app, owner.Css(css)) }

// TapAt clicks at a point of the window.
func TapAt(app *owner.App, x, y float64) error {
	return Named("click at a point", app.ClickAt(x, y, owner.ClickOpts{}, ""))
}

// WaitPresent waits for css.
func WaitPresent(app *owner.App, css string, within time.Duration) error {
	_, err := app.WaitFor(owner.WaitPresent(owner.Css(css)).WithTimeout(within), "")
	return Named("wait for "+css, err)
}

// WaitAbsent waits for css to leave the page.
func WaitAbsent(app *owner.App, css string, within time.Duration) error {
	_, err := app.WaitFor(owner.WaitAbsent(owner.Css(css)).WithTimeout(within), "")
	if err != nil {
		return fmt.Errorf("wait for %s to go: %w", css, err)
	}
	return nil
}

// WaitAny is the index of the first of locators that is present.
func WaitAny(app *owner.App, locators []owner.Locator, within time.Duration) (int64, error) {
	reply, err := app.WaitFor(owner.WaitAnyOf(locators, owner.StatePresent).WithTimeout(within), "")
	if err != nil {
		return 0, Named("wait for one of several elements", err)
	}
	return reply.Which, nil
}

// BodyHas says whether the page text shows needle now.
func BodyHas(app *owner.App, read ReadText, needle string) bool {
	body, err := read(app)
	return err == nil && liveapp.HasText(body, needle)
}

func waitBody(t owner.TB, app *owner.App, read ReadText, needle string, want bool, what string, within time.Duration) {
	t.Helper()
	liveapp.WaitUntil(t, what, within, func() (struct{}, bool, error) {
		text, err := read(app)
		return struct{}{}, err == nil && liveapp.HasText(text, needle) == want, err
	})
}

// WaitBodyHas fails the test when the page text does not show needle in time.
func WaitBodyHas(t owner.TB, app *owner.App, read ReadText, needle string, within time.Duration) {
	t.Helper()
	waitBody(t, app, read, needle, true, fmt.Sprintf("the page shows %q", needle), within)
}

// WaitBodyLacks fails the test when the page text still shows needle at the deadline.
func WaitBodyLacks(t owner.TB, app *owner.App, read ReadText, needle string, within time.Duration) {
	t.Helper()
	waitBody(t, app, read, needle, false, fmt.Sprintf("the page text no longer shows %q", needle), within)
}

// TextWithin says whether the normalized page text shows any of needles within the time.
func TextWithin(app *owner.App, needles []string, within time.Duration) bool {
	deadline := time.Now().Add(within)
	for {
		if text, err := BodyText(app); err == nil {
			for _, needle := range needles {
				if liveapp.HasText(text, needle) {
					return true
				}
			}
		}
		if time.Now().After(deadline) {
			return false
		}
		time.Sleep(250 * time.Millisecond)
	}
}

func checkedWithin(app *owner.App, css string, within time.Duration) bool {
	reply, err := app.Wait(owner.NewWaitSpec(owner.Css(css), owner.StateChecked).WithTimeout(within), "")
	return err == nil && reply.Matched
}

// Tick clicks the control at input, then each of fallbacks, until it reads checked. It is for a
// control whose input is drawn by its label or row.
func Tick(app *owner.App, input string, fallbacks []owner.Locator, settle, within time.Duration) error {
	if err := WaitPresent(app, input, within); err != nil {
		return err
	}
	for _, target := range append([]owner.Locator{owner.Css(input)}, fallbacks...) {
		if app.Click(target, owner.ClickOpts{}, "") == nil && checkedWithin(app, input, settle) {
			return nil
		}
	}
	return fmt.Errorf("tick the control: %q", input)
}

// Shot saves <name>.png in the scenario directory and keeps it as evidence.
func Shot(sc *owner.Scenario, app *owner.App, name string) error {
	path := filepath.Join(sc.Dir(), name+".png")
	if _, err := app.ScreenshotTo(path, "", ""); err != nil {
		return Named("save scenario screenshot", err)
	}
	sc.Keep(name, path)
	return nil
}

func encodeJSON(value any, indent string) ([]byte, error) {
	var out bytes.Buffer
	encoder := json.NewEncoder(&out)
	encoder.SetEscapeHTML(false)
	encoder.SetIndent("", indent)
	if err := encoder.Encode(value); err != nil {
		return nil, err
	}
	return bytes.TrimSuffix(out.Bytes(), []byte("\n")), nil
}

// WriteJSON writes value as indented JSON to name in the scenario directory.
func WriteJSON(sc *owner.Scenario, name string, value any) error {
	body, err := encodeJSON(value, "  ")
	if err != nil {
		return Named("encode the journey log", err)
	}
	return Named("write the journey log", os.WriteFile(filepath.Join(sc.Dir(), name), body, 0o644))
}

// Viewport sets the viewport and returns the size the window took.
func Viewport(app *owner.App, width, height uint32) (uint32, uint32, error) {
	w, h, err := app.SetViewport(width, height, "")
	return w, h, Named("set the viewport", err)
}

// Settle waits for ready with hidden animations finished.
func Settle(app *owner.App, ready string, within time.Duration) error {
	spec := owner.WaitPresent(owner.Css(ready)).WithTimeout(within).FinishingHiddenAnimations()
	_, err := app.WaitFor(spec, "")
	return Named("wait for the page to settle", err)
}

// ScrollContent turns the wheel by dy with the pointer in the content area, right of a sidebar.
func ScrollContent(app *owner.App, width, height uint32, dy float64) error {
	return Named("scroll the page", app.Wheel(float64(width)*0.62, float64(height)*0.55, 0, dy, ""))
}

// Park moves the pointer to the bottom right corner.
func Park(app *owner.App, width, height uint32) error {
	return Named("park the pointer", app.MoveTo(float64(width)-2, float64(height)-2, ""))
}

// HoverFirst moves the pointer to the first match that has a box; false when none has one.
func HoverFirst(app *owner.App, locator owner.Locator) (bool, error) {
	reply, err := app.Dom(locator, true, "")
	if err != nil {
		return false, fmt.Errorf("find %s: %w", locator.Describe(), err)
	}
	for _, found := range reply.Matches {
		if x, y, ok := found.Center(); ok {
			if err := app.MoveTo(x, y, ""); err != nil {
				return false, Named("move the pointer", err)
			}
			return true, nil
		}
	}
	return false, nil
}

// PaletteCommand is a command run from a command palette and the attribute that shows it took effect.
type PaletteCommand struct {
	Chord     string // opens the palette
	Input     string // the palette's text input
	Query     string // what is typed
	Selected  string // the command once it is the selected row
	Palette   string // the palette itself, which closes after the command
	Target    string
	Attribute string
	Value     string
}

// RunPaletteCommand runs command; beforeChoosing runs while the palette shows the selected row.
func RunPaletteCommand(app *owner.App, command PaletteCommand, within time.Duration, beforeChoosing func() error) error {
	if err := app.Key(command.Chord, ""); err != nil {
		return Named("open the command palette", err)
	}
	if err := filterPalette(app, command.Input, command.Query, command.Selected, within); err != nil {
		return err
	}
	if err := beforeChoosing(); err != nil {
		return err
	}
	if err := app.Key("enter", ""); err != nil {
		return Named("choose the command", err)
	}
	spec := owner.WaitAttribute(owner.Css(command.Target), command.Attribute, command.Value).WithTimeout(within)
	if _, err := app.WaitFor(spec, ""); err != nil {
		return Named("wait for the command to take effect", err)
	}
	return WaitAbsent(app, command.Palette, within)
}

func filterPalette(app *owner.App, input, query, selected string, within time.Duration) error {
	if err := WaitPresent(app, input, within); err != nil {
		return err
	}
	if err := app.TypeText(query, ""); err != nil {
		return Named("type the command", err)
	}
	return WaitPresent(app, selected, within)
}

// ActivatePaletteCommand, in a palette that is opening, types query, chooses the row selected and
// waits for palette to close.
func ActivatePaletteCommand(app *owner.App, input, query, selected, palette string, within time.Duration) error {
	if err := filterPalette(app, input, query, selected, within); err != nil {
		return err
	}
	if err := app.Key("enter", ""); err != nil {
		return Named("choose the command", err)
	}
	return WaitAbsent(app, palette, within)
}

// WindowMentions says whether any accessibility node of the window label mentions needle, ignoring
// case. A window that cannot be read is an error, so an absence check cannot pass unread.
func WindowMentions(app *owner.App, label, needle string) (bool, error) {
	reply, err := app.Ax(label, "")
	if err != nil {
		return false, fmt.Errorf("ax %s: %w", label, err)
	}
	needle = strings.ToLower(needle)
	for _, node := range reply.Nodes {
		text, err := encodeJSON(node, "")
		if err != nil {
			return false, fmt.Errorf("ax %s: %w", label, err)
		}
		if strings.Contains(strings.ToLower(string(text)), needle) {
			return true, nil
		}
	}
	return false, nil
}

// IsChosen says whether the one element at locator reads as checked, pressed or selected.
func IsChosen(app *owner.App, locator owner.Locator) bool {
	found, err := app.DomOne(locator, "")
	if err != nil {
		return false
	}
	for _, name := range []string{"aria-checked", "aria-pressed", "aria-selected"} {
		if value, ok := found.Attr(name); ok && value == "true" {
			return true
		}
	}
	return false
}

// VisibleCenter is the centre of the index-th visible match; false when there is none or it has no box.
func VisibleCenter(app *owner.App, locator owner.Locator, index int) (x, y float64, ok bool, err error) {
	reply, err := app.Dom(locator, true, "")
	if err != nil {
		return 0, 0, false, fmt.Errorf("read %s: %w", locator.Describe(), err)
	}
	for _, found := range reply.Matches {
		if !found.Visible {
			continue
		}
		if index == 0 {
			x, y, ok = found.Center()
			return x, y, ok, nil
		}
		index--
	}
	return 0, 0, false, nil
}

// FirstUsable is the first match that is visible, enabled and has a box; nil when there is none.
func FirstUsable(app *owner.App, css string) (*owner.DomMatch, error) {
	matches, err := All(app, css)
	if err != nil {
		return nil, err
	}
	for _, found := range matches {
		_, _, boxed := found.Center()
		if found.Visible && boxed && (found.State.Disabled == nil || !*found.State.Disabled) {
			return &found, nil
		}
	}
	return nil, nil
}

// Attribute is the attribute name of the one element at css; empty when it has none.
func Attribute(app *owner.App, css, name string) (string, error) {
	found, err := app.DomOne(owner.Css(css), "")
	if err != nil {
		return "", fmt.Errorf("read %s: %w", css, err)
	}
	return found.AttrOr(name, ""), nil
}

// WaitAttribute waits for the attribute name of css to read value.
func WaitAttribute(app *owner.App, css, name, value string, within time.Duration) error {
	_, err := app.WaitFor(owner.WaitAttribute(owner.Css(css), name, value).WithTimeout(within), "")
	if err != nil {
		return fmt.Errorf("wait for %s to read %s=%s: %w", css, name, value, err)
	}
	return nil
}

// WaitTrimmedText fails the test unless the trimmed text of the one element at css becomes want.
func WaitTrimmedText(t owner.TB, app *owner.App, css, want, what string, within time.Duration) {
	t.Helper()
	liveapp.WaitUntil(t, what, within, func() (struct{}, bool, error) {
		found, err := app.DomOne(owner.Css(css), "")
		return struct{}{}, err == nil && strings.TrimSpace(found.Text) == want, err
	})
}

// OutsideWidth is the visible matches of css that leave a width wide window sideways, one line each.
func OutsideWidth(app *owner.App, css string, width uint32) ([]string, error) {
	matches, err := All(app, css)
	if err != nil {
		return nil, err
	}
	number := func(v float64) string { return strconv.FormatFloat(v, 'f', -1, 64) }
	out := []string{}
	for _, found := range matches {
		bounds := Rect(found)
		if !found.Visible || bounds == nil || bounds.WithinWidth(width) {
			continue
		}
		name, labelled := found.Attr("aria-label")
		if !labelled {
			name = strings.TrimSpace(found.Text)
		}
		out = append(out, fmt.Sprintf("%s at x=%s w=%s", name, number(bounds.X), number(bounds.W)))
	}
	return out, nil
}

// WindowJSON is the frame of the window label as report JSON: nil while hidden, {"error": ...} when
// unreadable.
func WindowJSON(app *owner.App, label string) any {
	found, err := WindowFrame(app, label)
	switch {
	case err != nil:
		return map[string]any{"error": err.Error()}
	case found == nil:
		return nil
	}
	return found.ToJSON()
}

// PairSample is one reading of a window and its companion.
type PairSample struct {
	Since     time.Duration // since the watch started
	Primary   *desktopcapture.Rect
	Companion *desktopcapture.Rect
}

// WatchCompanionWindow samples both windows every gap until afterFirst has passed since the
// companion first showed, or giveUp without it. A primary read error fails; a companion one reads as
// hidden.
func WatchCompanionWindow(app *owner.App, primary, companion string, afterFirst, giveUp, gap time.Duration) ([]PairSample, error) {
	start := time.Now()
	var firstSeen time.Time
	var samples []PairSample
	for {
		primaryFrame, err := WindowFrame(app, primary)
		if err != nil {
			return nil, err
		}
		companionFrame, err := WindowFrame(app, companion)
		if err != nil {
			companionFrame = nil
		}
		taken := PairSample{Since: time.Since(start), Primary: primaryFrame, Companion: companionFrame}
		if firstSeen.IsZero() && taken.Companion != nil {
			firstSeen = time.Now()
		}
		samples = append(samples, taken)
		if !firstSeen.IsZero() && time.Since(firstSeen) >= afterFirst {
			break
		}
		if firstSeen.IsZero() && time.Since(start) >= giveUp {
			break
		}
		time.Sleep(gap)
	}
	return samples, nil
}

// KeepReport writes body to <name>/report.json in the scenario directory and keeps it as evidence.
func KeepReport(sc *owner.Scenario, name string, body any) error {
	dir := filepath.Join(sc.Dir(), name)
	path := filepath.Join(dir, "report.json")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return Named("create the report folder", err)
	}
	text, err := encodeJSON(body, "  ")
	if err != nil {
		return Named("serialise the report", err)
	}
	if err := os.WriteFile(path, text, 0o644); err != nil {
		return Named("write the report", err)
	}
	sc.Keep(name, path)
	return nil
}

// AssertCaptures fails the test unless every <name>.png in the scenario directory has bytes; it
// returns their index rows.
func AssertCaptures(t owner.TB, sc *owner.Scenario, names []string) []map[string]any {
	t.Helper()
	captures := make([]map[string]any, 0, len(names))
	for _, name := range names {
		var size int64
		if meta, err := os.Stat(filepath.Join(sc.Dir(), name+".png")); err == nil {
			size = meta.Size()
		}
		captures = append(captures, map[string]any{"case": name, "file": name + ".png", "bytes": size})
	}
	for _, entry := range captures {
		if entry["bytes"].(int64) <= 0 {
			t.Fatalf("capture %v is empty", entry)
		}
	}
	return captures
}

// Rect is the box of a DOM match; nil when it has none.
func Rect(found owner.DomMatch) *desktopcapture.Rect {
	x, y, w, h, ok := found.Rect()
	if !ok {
		return nil
	}
	return &desktopcapture.Rect{X: x, Y: y, W: w, H: h}
}

// Control is a control with its accessible label, tooltip text and box.
type Control struct {
	Aria string
	Tip  string
	Rect *desktopcapture.Rect
}

// Controls is the visible controls at css; tipAttribute holds each one's tooltip text.
func Controls(app *owner.App, css, tipAttribute string) ([]Control, error) {
	matches, err := All(app, css)
	if err != nil {
		return nil, err
	}
	var out []Control
	for _, found := range matches {
		if !found.Visible {
			continue
		}
		control := Control{Aria: found.AttrOr("aria-label", ""), Tip: found.AttrOr(tipAttribute, "")}
		control.Rect = Rect(found)
		out = append(out, control)
	}
	return out, nil
}

// AssertControlsClean fails the test when the area has no control, a control leaves the window or
// two overlap; a control without a box is an error.
func AssertControlsClean(t owner.TB, controls []Control, width, height uint32, context, area string) error {
	t.Helper()
	if len(controls) == 0 {
		t.Fatalf("%s: the %s shows no rows", context, area)
	}
	for _, control := range controls {
		if control.Rect == nil {
			return fmt.Errorf("%s: %s row %q has no box", context, area, control.Tip)
		}
		if !control.Rect.Inside(width, height) {
			t.Fatalf("%s: %s row %q sits outside the window: %+v", context, area, control.Tip, *control.Rect)
		}
	}
	for index, first := range controls {
		for _, second := range controls[index+1:] {
			if first.Rect != nil && second.Rect != nil && first.Rect.Overlaps(*second.Rect) {
				t.Fatalf("%s: %s rows %q and %q overlap", context, area, first.Tip, second.Tip)
			}
		}
	}
	return nil
}

// AssertTooltipClear checks that the visible tooltip reads tip, stays inside the window and covers
// none of controls, and returns its text and box.
func AssertTooltipClear(t owner.TB, app *owner.App, controls []Control, tip string, width, height uint32, context, area string, within time.Duration) (map[string]any, error) {
	t.Helper()
	tooltip := owner.Role("tooltip", nil)
	if _, err := app.WaitFor(owner.WaitVisible(tooltip).WithTimeout(within), ""); err != nil {
		return nil, Named("wait for the tooltip", err)
	}
	shown, err := app.DomOne(tooltip, "")
	if err != nil {
		return nil, Named("read the tooltip", err)
	}
	if !liveapp.HasText(shown.Text, tip) {
		t.Fatalf("%s: the tooltip reads %q, wanted %q", context, shown.Text, tip)
	}
	found := Rect(shown)
	if found == nil {
		return nil, errors.New(context + ": the " + tip + " tooltip has no box")
	}
	if !found.Inside(width, height) {
		t.Fatalf("%s: the %s tooltip leaves the window: %+v", context, tip, *found)
	}
	var covered []string
	for _, control := range controls {
		if control.Rect != nil && control.Rect.Overlaps(*found) {
			covered = append(covered, control.Tip)
		}
	}
	if len(covered) != 0 {
		t.Fatalf("%s: the %s tooltip covers %s controls %q", context, tip, area, covered)
	}
	return map[string]any{"text": shown.Text, "x": found.X, "y": found.Y, "w": found.W, "h": found.H}, nil
}

// WindowFrame is the frame of the native window label; nil while it is not visible.
func WindowFrame(app *owner.App, label string) (*desktopcapture.Rect, error) {
	reply, err := app.Ax(label, "")
	if err != nil {
		return nil, fmt.Errorf("ax %s: %w", label, err)
	}
	if reply.Visible == nil || !*reply.Visible {
		return nil, nil
	}
	frame := Rect(owner.DomMatch{Bounds: reply.Frame})
	if frame == nil {
		shown, err := encodeJSON(reply.Frame, "")
		if err != nil {
			shown = []byte(fmt.Sprint(reply.Frame))
		}
		return nil, fmt.Errorf("ax %s returned a frame that is not a rectangle: %s", label, shown)
	}
	return frame, nil
}

// FrameScale is the backing scale the app reports for label; 1 when it reports none.
func FrameScale(app *owner.App, label string) float64 {
	reply, err := app.Ax(label, "")
	if err != nil {
		return 1
	}
	if frame, ok := reply.Frame.(map[string]any); ok {
		if scale, ok := frame["scale"].(float64); ok {
			return scale
		}
	}
	return 1
}

// WaitWindowVisible fails the test unless the window label shows in time.
func WaitWindowVisible(t owner.TB, app *owner.App, label string, timeout time.Duration) desktopcapture.Rect {
	t.Helper()
	return liveapp.WaitUntil(t, "the "+label+" window is visible", timeout, func() (desktopcapture.Rect, bool, error) {
		frame, err := WindowFrame(app, label)
		if frame == nil {
			return desktopcapture.Rect{}, false, err
		}
		return *frame, true, nil
	})
}

// WaitWindowHidden fails the test unless the window label hides in time.
func WaitWindowHidden(t owner.TB, app *owner.App, label string, timeout time.Duration) {
	t.Helper()
	liveapp.WaitUntil(t, "the "+label+" window is hidden", timeout, func() (struct{}, bool, error) {
		frame, err := WindowFrame(app, label)
		return struct{}{}, err == nil && frame == nil, err
	})
}

// ObserveWindows is the app's visible windows among primary (a read error fails) and companions (one
// that cannot be read is left out).
func ObserveWindows(app *owner.App, primary string, companions []string) ([]desktopcapture.Obs, error) {
	var found []desktopcapture.Obs
	observe := func(label string, rect desktopcapture.Rect) {
		found = append(found, desktopcapture.Obs{Label: label, Rect: rect, Scale: FrameScale(app, label)})
	}
	frame, err := WindowFrame(app, primary)
	if err != nil {
		return nil, err
	}
	if frame != nil {
		observe(primary, *frame)
	}
	for _, label := range companions {
		if frame, err := WindowFrame(app, label); err == nil && frame != nil {
			observe(label, *frame)
		}
	}
	return found, nil
}
