package appdriver

import (
	"fmt"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/desktopcapture"
	"github.com/bogusyogi/rightkit/qa/go/desktopinput"
	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// WaitUserIdle fails the test with what unless, within the time, nobody has touched the keyboard or
// pointer for idle. A system click needs that.
func WaitUserIdle(t owner.TB, what string, idle, within time.Duration) {
	t.Helper()
	liveapp.WaitUntil(t, what, within, func() (struct{}, bool, error) {
		since, err := desktopinput.UserIdle()
		if err == nil && since < idle {
			time.Sleep(time.Second)
		}
		return struct{}{}, err == nil && since >= idle, err
	})
}

// NativeClick has the app send a system click at the screen point, only while the user is idle.
func NativeClick(s Doer, label, button string, x, y int) error {
	var reply struct {
		OK     bool   `json:"ok"`
		Reason string `json:"reason"`
	}
	params := owner.Params{"label": label, "action": "click", "button": button, "x": x, "y": y, "requires_idle": true}
	if err := order(s, "native_input", params, &reply); err != nil {
		return fmt.Errorf("native_input click %s: %w", label, err)
	}
	if !reply.OK {
		return fmt.Errorf("BLOCKED: the click on %s was not sent: %s", label, reply.Reason)
	}
	return nil
}

// FrameProbe is a liveapp.WaitUntil probe: the frame of the window label once accept takes it.
func FrameProbe(s Doer, label string, accept func(desktopcapture.Rect) bool) func() (desktopcapture.Rect, bool, error) {
	return func() (desktopcapture.Rect, bool, error) {
		frame, err := WindowFrame(s, label)
		if err != nil || frame == nil || !accept(*frame) {
			return desktopcapture.Rect{}, false, err
		}
		return *frame, true, nil
	}
}
