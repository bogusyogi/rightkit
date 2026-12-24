package appdriver

import (
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// Page is a session that also waits for its page; a *rightctl.Session is one.
type Page interface {
	Doer
	WaitFor(condition map[string]any, limit time.Duration)
}

func read(s Doer, locator owner.Locator, every bool) (owner.DomReply, error) {
	reply, err := dom(s, locator, every)
	return reply, named("read "+locator.Describe(), err)
}

// First is the first match of css; nil when there is none.
func First(s Doer, css string) (*owner.DomMatch, error) {
	reply, err := read(s, owner.Css(css), false)
	if err != nil || len(reply.Matches) == 0 {
		return nil, err
	}
	return &reply.Matches[0], nil
}

// Count is how many elements css matches.
func Count(s Doer, css string) (uint64, error) {
	reply, err := read(s, owner.Css(css), false)
	return reply.Count, err
}

// TextOf is the text of the first match of css, its whitespace collapsed; nil when there is none.
func TextOf(s Doer, css string) (*string, error) {
	found, err := First(s, css)
	if err != nil || found == nil {
		return nil, err
	}
	text := liveapp.Norm(found.Text)
	return &text, nil
}

// RawBodyText is the text of the page as it is; a page without a body is an error.
func RawBodyText(s Doer) (string, error) {
	body, err := First(s, "body")
	if err != nil {
		return "", err
	}
	if body == nil {
		return "", errors.New("the page has no body")
	}
	return body.Text, nil
}

// RequireOne is the one element at css; the test fails, naming it what, unless there is exactly one.
func RequireOne(t owner.TB, s Doer, css, what string) owner.DomMatch {
	t.Helper()
	found, err := domOne(s, owner.Css(css))
	if err != nil {
		t.Fatalf("%s: %v", what, err)
	}
	return found
}

// Click sends a click on locator, without waiting for it.
func Click(s Doer, locator owner.Locator) error {
	return named("click "+locator.Describe(), order(s, "click", locator.JSON(), nil))
}

// ClickByText clicks the first match of css whose trimmed text is text, such as one button of a dialog.
func ClickByText(s Doer, css, text string) error {
	matches, err := All(s, css)
	if err != nil {
		return err
	}
	for _, found := range matches {
		if strings.TrimSpace(found.Text) != text {
			continue
		}
		x, y, ok := found.Center()
		if !ok {
			return fmt.Errorf("the element %q at %s has no box", text, css)
		}
		return named("click "+text, order(s, "click", owner.Params{"x": x, "y": y}, nil))
	}
	return fmt.Errorf("no element at %s reads %q", css, text)
}

// SetViewport asks for a viewport of width by height and returns the size it settled at.
func SetViewport(s Doer, width, height uint32) (uint32, uint32, error) {
	var reply struct {
		Width             uint32 `json:"width"`
		Height            uint32 `json:"height"`
		Settled           bool   `json:"settled"`
		PlacementTimedOut *bool  `json:"placementTimedOut"`
	}
	if err := order(s, "set_viewport", owner.Params{"width": width, "height": height}, &reply); err != nil {
		return 0, 0, named("set the viewport", err)
	}
	if !reply.Settled || reply.PlacementTimedOut == nil || *reply.PlacementTimedOut || reply.Width == 0 || reply.Height == 0 {
		return 0, 0, fmt.Errorf("set_viewport did not settle after placement: %+v", reply)
	}
	return reply.Width, reply.Height, nil
}

// WaitAny waits until one of locators is present and returns its index.
func WaitAny(s Doer, locators []owner.Locator, within time.Duration) (int64, error) {
	reply, err := waitFor(s, owner.WaitAnyOf(locators, owner.StatePresent).WithTimeout(within))
	if err != nil {
		return 0, named("wait for one of several elements", err)
	}
	if reply.Which < 0 || reply.Which >= int64(len(locators)) {
		return 0, fmt.Errorf("the wait matched no listed element: %d", reply.Which)
	}
	return reply.Which, nil
}

// Settle waits until ready is present, with the animations of a hidden window finished. It fails the test.
func Settle(s Page, ready string, within time.Duration) {
	s.WaitFor(map[string]any{"selector": ready, "state": "present", "finishHiddenAnimations": true}, within)
}

// Wheel scrolls by dy with the pointer at x, y.
func Wheel(s Doer, x, y, dy float64) error {
	return named("scroll the page", order(s, "wheel", owner.Params{"x": x, "y": y, "dx": 0, "dy": dy}, nil))
}

// Park moves the pointer to the far corner of a window of width by height, off its controls.
func Park(s Doer, width, height uint32) error {
	return named("park the pointer", order(s, "move", owner.Params{"x": float64(width) - 2, "y": float64(height) - 2}, nil))
}

// HoverFirst moves the pointer over the first match of locator that has a box; false when none has.
func HoverFirst(s Doer, locator owner.Locator) (bool, error) {
	reply, err := read(s, locator, true)
	if err != nil {
		return false, err
	}
	for _, found := range reply.Matches {
		x, y, ok := found.Center()
		if !ok {
			continue
		}
		if err := order(s, "move", owner.Params{"x": x, "y": y}, nil); err != nil {
			return false, named("hover "+locator.Describe(), err)
		}
		return true, nil
	}
	return false, nil
}
