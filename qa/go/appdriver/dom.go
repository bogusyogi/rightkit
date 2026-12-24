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

// Doer sends one order of the dev entry. A *rightctl.Session is one.
type Doer interface {
	Do(method string, params map[string]any) (json.RawMessage, error)
}

// One order may take a minute at most, so a longer wait is several.
const longestWait = 50 * time.Second

func order(s Doer, method string, params owner.Params, out any) error {
	raw, err := s.Do(method, params)
	if err != nil || out == nil {
		return err
	}
	if err := json.Unmarshal(raw, out); err != nil {
		return fmt.Errorf("%s: its result has another form: %w", method, err)
	}
	return nil
}

func dom(s Doer, locator owner.Locator, every bool) (owner.DomReply, error) {
	params := locator.JSON()
	params["all"] = every
	var reply owner.DomReply
	err := order(s, "dom", params, &reply)
	return reply, err
}

func domOne(s Doer, locator owner.Locator) (owner.DomMatch, error) {
	reply, err := dom(s, locator, false)
	if err != nil {
		return owner.DomMatch{}, err
	}
	if reply.Count != 1 || len(reply.Matches) == 0 {
		return owner.DomMatch{}, fmt.Errorf("%s matched %d elements, not one", locator.Describe(), reply.Count)
	}
	return reply.Matches[0], nil
}

// All is every match of css.
func All(s Doer, css string) ([]owner.DomMatch, error) {
	reply, err := dom(s, owner.Css(css), true)
	if err != nil {
		return nil, fmt.Errorf("read %s: %w", css, err)
	}
	return reply.Matches, nil
}

// BodyText is the text of the page, its whitespace collapsed; empty when there is no body.
func BodyText(s Doer) (string, error) {
	reply, err := dom(s, owner.Css("body"), false)
	if err != nil || len(reply.Matches) == 0 {
		return "", err
	}
	return liveapp.Norm(reply.Matches[0].Text), nil
}

// ax reads the native window label.
func ax(s Doer, label string) (owner.AxReply, error) {
	var reply owner.AxReply
	err := order(s, "ax", owner.Params{"target": label}, &reply)
	return reply, err
}

// waitFor is an error when spec did not come true in its time.
func waitFor(s Doer, spec owner.WaitSpec) (owner.WaitReply, error) {
	deadline := time.Now().Add(spec.Timeout)
	for {
		part := spec.WithTimeout(max(min(time.Until(deadline), longestWait), time.Millisecond))
		var reply owner.WaitReply
		if err := order(s, "wait", part.Params(""), &reply); err != nil {
			return reply, err
		}
		if reply.Matched || !time.Now().Before(deadline) {
			return reply.Require(spec.Describe())
		}
		time.Sleep(20 * time.Millisecond)
	}
}

func waitPresent(s Doer, css string, within time.Duration) error {
	_, err := waitFor(s, owner.WaitPresent(owner.Css(css)).WithTimeout(within))
	return named("wait for "+css, err)
}

func waitAbsent(s Doer, css string, within time.Duration) error {
	_, err := waitFor(s, owner.WaitAbsent(owner.Css(css)).WithTimeout(within))
	return named("wait for "+css+" to go", err)
}

// ReadText is how a journey reads the page text: BodyText, RawBodyText or its own.
type ReadText func(s Doer) (string, error)

// Squash removes every whitespace character.
func Squash(text string) string { return strings.Join(strings.Fields(text), "") }

// BodyHas says whether the page text shows needle now.
func BodyHas(s Doer, read ReadText, needle string) bool {
	body, err := read(s)
	return err == nil && liveapp.HasText(body, needle)
}

func waitBody(t owner.TB, s Doer, read ReadText, needle string, want bool, what string, within time.Duration) {
	t.Helper()
	liveapp.WaitUntil(t, what, within, func() (struct{}, bool, error) {
		text, err := read(s)
		return struct{}{}, err == nil && liveapp.HasText(text, needle) == want, err
	})
}

// WaitBodyHas fails the test when the page text does not show needle in time.
func WaitBodyHas(t owner.TB, s Doer, read ReadText, needle string, within time.Duration) {
	t.Helper()
	waitBody(t, s, read, needle, true, fmt.Sprintf("the page shows %q", needle), within)
}

// WaitBodyLacks fails the test when the page text still shows needle at the deadline.
func WaitBodyLacks(t owner.TB, s Doer, read ReadText, needle string, within time.Duration) {
	t.Helper()
	waitBody(t, s, read, needle, false, fmt.Sprintf("the page text no longer shows %q", needle), within)
}

// TextWithin says whether the normalized page text shows any of needles within the time.
func TextWithin(s Doer, needles []string, within time.Duration) bool {
	deadline := time.Now().Add(within)
	for {
		if text, err := BodyText(s); err == nil {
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

func checkedWithin(s Doer, css string, within time.Duration) bool {
	_, err := waitFor(s, owner.NewWaitSpec(owner.Css(css), owner.StateChecked).WithTimeout(within))
	return err == nil
}

// Tick clicks the control at input, then each of fallbacks, until it reads checked. It is for a
// control whose input is drawn by its label or row.
func Tick(s Doer, input string, fallbacks []owner.Locator, settle, within time.Duration) error {
	if err := waitPresent(s, input, within); err != nil {
		return err
	}
	for _, target := range append([]owner.Locator{owner.Css(input)}, fallbacks...) {
		if order(s, "click", target.JSON(), nil) == nil && checkedWithin(s, input, settle) {
			return nil
		}
	}
	return fmt.Errorf("tick the control: %q", input)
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

// WriteJSON writes value as indented JSON to name in dir.
func WriteJSON(dir string, name string, value any) error {
	body, err := encodeJSON(value, "  ")
	if err != nil {
		return named("encode the journey log", err)
	}
	return named("write the journey log", os.WriteFile(filepath.Join(dir, name), body, 0o644))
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
func RunPaletteCommand(s Doer, command PaletteCommand, within time.Duration, beforeChoosing func() error) error {
	if err := order(s, "key", owner.Params{"key": command.Chord}, nil); err != nil {
		return named("open the command palette", err)
	}
	if err := filterPalette(s, command.Input, command.Query, command.Selected, within); err != nil {
		return err
	}
	if err := beforeChoosing(); err != nil {
		return err
	}
	if err := order(s, "key", owner.Params{"key": "enter"}, nil); err != nil {
		return named("choose the command", err)
	}
	spec := owner.WaitAttribute(owner.Css(command.Target), command.Attribute, command.Value).WithTimeout(within)
	if _, err := waitFor(s, spec); err != nil {
		return named("wait for the command to take effect", err)
	}
	return waitAbsent(s, command.Palette, within)
}

func filterPalette(s Doer, input, query, selected string, within time.Duration) error {
	if err := waitPresent(s, input, within); err != nil {
		return err
	}
	if err := order(s, "type", owner.Params{"text": query}, nil); err != nil {
		return named("type the command", err)
	}
	return waitPresent(s, selected, within)
}

// ActivatePaletteCommand, in a palette that is opening, types query, chooses the row selected and
// waits for palette to close.
func ActivatePaletteCommand(s Doer, input, query, selected, palette string, within time.Duration) error {
	if err := filterPalette(s, input, query, selected, within); err != nil {
		return err
	}
	if err := order(s, "key", owner.Params{"key": "enter"}, nil); err != nil {
		return named("choose the command", err)
	}
	return waitAbsent(s, palette, within)
}

// WindowMentions says whether any accessibility node of the window label mentions needle, ignoring
// case. A window that cannot be read is an error, so an absence check cannot pass unread.
func WindowMentions(s Doer, label, needle string) (bool, error) {
	reply, err := ax(s, label)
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
func IsChosen(s Doer, locator owner.Locator) bool {
	found, err := domOne(s, locator)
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
func VisibleCenter(s Doer, locator owner.Locator, index int) (x, y float64, ok bool, err error) {
	reply, err := dom(s, locator, true)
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
func FirstUsable(s Doer, css string) (*owner.DomMatch, error) {
	matches, err := All(s, css)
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
func Attribute(s Doer, css, name string) (string, error) {
	found, err := domOne(s, owner.Css(css))
	if err != nil {
		return "", fmt.Errorf("read %s: %w", css, err)
	}
	return found.AttrOr(name, ""), nil
}

// WaitTrimmedText fails the test unless the trimmed text of the one element at css becomes want.
func WaitTrimmedText(t owner.TB, s Doer, css, want, what string, within time.Duration) {
	t.Helper()
	liveapp.WaitUntil(t, what, within, func() (struct{}, bool, error) {
		found, err := domOne(s, owner.Css(css))
		return struct{}{}, err == nil && strings.TrimSpace(found.Text) == want, err
	})
}

// OutsideWidth is the visible matches of css that leave a width wide window sideways, one line each.
func OutsideWidth(s Doer, css string, width uint32) ([]string, error) {
	matches, err := All(s, css)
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
func WindowJSON(s Doer, label string) any {
	found, err := WindowFrame(s, label)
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
func WatchCompanionWindow(s Doer, primary, companion string, afterFirst, giveUp, gap time.Duration) ([]PairSample, error) {
	start := time.Now()
	var firstSeen time.Time
	var samples []PairSample
	for {
		primaryFrame, err := WindowFrame(s, primary)
		if err != nil {
			return nil, err
		}
		companionFrame, err := WindowFrame(s, companion)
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

// KeepReport writes body to <name>/report.json in the evidence folder.
func KeepReport(evidence, name string, body any) error {
	dir := filepath.Join(evidence, name)
	path := filepath.Join(dir, "report.json")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return named("create the report folder", err)
	}
	text, err := encodeJSON(body, "  ")
	if err != nil {
		return named("serialise the report", err)
	}
	if err := os.WriteFile(path, text, 0o644); err != nil {
		return named("write the report", err)
	}
	return nil
}

// AssertCaptures fails the test unless every <name>.png in evidence has bytes; it
// returns their index rows.
func AssertCaptures(t owner.TB, evidence string, names []string) []map[string]any {
	t.Helper()
	captures := make([]map[string]any, 0, len(names))
	for _, name := range names {
		var size int64
		if meta, err := os.Stat(filepath.Join(evidence, name+".png")); err == nil {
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
func Controls(s Doer, css, tipAttribute string) ([]Control, error) {
	matches, err := All(s, css)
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
func AssertTooltipClear(t owner.TB, s Doer, controls []Control, tip string, width, height uint32, context, area string, within time.Duration) (map[string]any, error) {
	t.Helper()
	tooltip := owner.Role("tooltip", nil)
	if _, err := waitFor(s, owner.WaitVisible(tooltip).WithTimeout(within)); err != nil {
		return nil, named("wait for the tooltip", err)
	}
	shown, err := domOne(s, tooltip)
	if err != nil {
		return nil, named("read the tooltip", err)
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
func WindowFrame(s Doer, label string) (*desktopcapture.Rect, error) {
	reply, err := ax(s, label)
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

// WaitWindowVisible fails the test unless the window label shows in time.
func WaitWindowVisible(t owner.TB, s Doer, label string, timeout time.Duration) desktopcapture.Rect {
	t.Helper()
	return liveapp.WaitUntil(t, "the "+label+" window is visible", timeout, func() (desktopcapture.Rect, bool, error) {
		frame, err := WindowFrame(s, label)
		if frame == nil {
			return desktopcapture.Rect{}, false, err
		}
		return *frame, true, nil
	})
}

// WaitWindowHidden fails the test unless the window label hides in time.
func WaitWindowHidden(t owner.TB, s Doer, label string, timeout time.Duration) {
	t.Helper()
	liveapp.WaitUntil(t, "the "+label+" window is hidden", timeout, func() (struct{}, bool, error) {
		frame, err := WindowFrame(s, label)
		return struct{}{}, err == nil && frame == nil, err
	})
}

// frameScale is the backing scale the app reports for label; 1 when it reports none.
func frameScale(s Doer, label string) float64 {
	reply, err := ax(s, label)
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

// ObserveWindows is the app's visible windows among primary (a read error fails) and companions (one
// that cannot be read is left out).
func ObserveWindows(s Doer, primary string, companions []string) ([]desktopcapture.Obs, error) {
	var found []desktopcapture.Obs
	observe := func(label string, rect desktopcapture.Rect) {
		found = append(found, desktopcapture.Obs{Label: label, Rect: rect, Scale: frameScale(s, label)})
	}
	frame, err := WindowFrame(s, primary)
	if err != nil {
		return nil, err
	}
	if frame != nil {
		observe(primary, *frame)
	}
	for _, label := range companions {
		if frame, err := WindowFrame(s, label); err == nil && frame != nil {
			observe(label, *frame)
		}
	}
	return found, nil
}
