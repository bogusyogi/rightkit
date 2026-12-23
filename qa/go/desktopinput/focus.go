package desktopinput

import (
	"context"
	"errors"
	"fmt"
	"time"
)

// ErrFocusLost is the cause of a watch context, and part of a key error, when the focus went away.
var ErrFocusLost = errors.New("desktopinput: the keyboard focus was lost")

const focusPoll = 10 * time.Millisecond

// focusState latches the first loss: focus that comes back does not undo it.
type focusState struct{ lost bool }

// observe takes one reading and reports whether it is the one that lost the focus.
func (s *focusState) observe(focused bool) bool {
	if s.lost || focused {
		return false
	}
	s.lost = true
	return true
}

// watchFocus returns a child of ctx that is cancelled with ErrFocusLost at the first reading without
// focus, the reading taken before it returns included.
func watchFocus(ctx context.Context, every time.Duration, focused func() bool) (context.Context, context.CancelCauseFunc) {
	child, cancel := context.WithCancelCause(ctx)
	state := &focusState{}
	if state.observe(focused()) {
		cancel(ErrFocusLost)
		return child, cancel
	}
	go func() {
		ticker := time.NewTicker(every)
		defer ticker.Stop()
		for {
			select {
			case <-child.Done():
				return
			case <-ticker.C:
				if state.observe(focused()) {
					cancel(ErrFocusLost)
					return
				}
			}
		}
	}()
	return child, cancel
}

// holdFocused waits for hold and fails at the first reading without focus.
func holdFocused(hold time.Duration, focused func() bool) error {
	end := time.Now().Add(hold)
	for {
		if !focused() {
			return fmt.Errorf("while the keys were held: %w", ErrFocusLost)
		}
		left := time.Until(end)
		if left <= 0 {
			return nil
		}
		time.Sleep(min(left, focusPoll))
	}
}
