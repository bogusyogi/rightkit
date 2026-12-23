//go:build !((windows || (darwin && !ios)) && (amd64 || arm64))

package desktopinput

import (
	"context"
	"os/exec"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/desktopcapture"
)

type desktop struct{}

func (*desktop) requireFocus() error { return errUnsupported }
func (*desktop) restore() error      { return errUnsupported }

func takeDesktop(context.Context) (*desktop, error) { return nil, errUnsupported }

func keyEvents([]Key) (func() error, func() error, error) { return nil, nil, errUnsupported }

func targetSupported() error { return errUnsupported }

func detach(*exec.Cmd) {}

func shieldTarget() {}

func runPasteWindow(string, <-chan request, func(response)) error { return errUnsupported }

func frontProgram(*PasteTarget) (string, bool) { return "unknown", false }

func quickFocus(*PasteTarget) bool { return false }

func playSpeakers(context.Context, string, float32, time.Duration) error { return errUnsupported }

func parkPointer(int, int) error { return errUnsupported }

func userIdle() (time.Duration, error) { return 0, errUnsupported }

func openGrabber(desktopcapture.Rect) (func(context.Context, string) error, func(), error) {
	return nil, nil, errUnsupported
}
