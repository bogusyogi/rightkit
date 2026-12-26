package desktopinput

import (
	"context"
	"errors"
	"fmt"
	"time"
)

const defaultHold = 80 * time.Millisecond

// pressHeld presses keys in order, holds them while focused stays true and releases them in reverse
// order, also after an error, a panic or an interrupt. tell names the keys that are down to the
// process that releases them if this one dies (nil: none). Nothing is sent unless focused holds
// right before the press. up is the moment just before the release.
func pressHeld(keys []Key, hold time.Duration, focused func() bool, tell func([]Key) error) (up time.Time, err error) {
	if len(keys) == 0 {
		return up, errors.New("desktopinput: no key to press")
	}
	if hold <= 0 {
		hold = defaultHold
	}
	if err := fitsTestDeadline(hold); err != nil {
		return up, fmt.Errorf("no key was sent: %w", err)
	}
	press, release, err := keyEvents(keys)
	if err != nil {
		return up, err
	}
	letGo, err := undoable(func() (func() error, error) {
		if err := tell(keys); err != nil {
			return nil, fmt.Errorf("no key was sent: %w", err)
		}
		if !focused() {
			return func() error { return tell(nil) }, fmt.Errorf("no key was sent: %w", ErrFocusLost)
		}
		undo := func() error {
			up = time.Now()
			if err := release(); err != nil {
				// The keeper still names the keys and releases them when this process ends.
				return fmt.Errorf("desktopinput: release the keys: %w", err)
			}
			return tell(nil)
		}
		if err := press(); err != nil {
			return undo, fmt.Errorf("desktopinput: press the keys: %w", err)
		}
		return undo, nil
	})
	if err != nil {
		return up, err
	}
	defer func() { err = errors.Join(err, letGo()) }()
	err = holdFocused(hold, focused)
	err = errors.Join(err, letGo())
	return up, err
}

// PressChord presses keys together into target, which must have the focus.
func PressChord(target *PasteTarget, keys []Key, hold time.Duration) error {
	if target == nil {
		return errors.New("desktopinput: no paste target; no key was sent")
	}
	if err := target.RequireFocus(); err != nil {
		return fmt.Errorf("no key was sent: %w", err)
	}
	_, err := pressHeld(keys, hold, target.focused, target.tellKeys)
	return err
}

// HoldKey holds one key into target and returns the moment just before its release.
func HoldKey(target *PasteTarget, key Key, hold time.Duration) (up time.Time, err error) {
	if target == nil {
		return up, errors.New("desktopinput: no paste target; no key was sent")
	}
	if err := target.RequireFocus(); err != nil {
		return up, fmt.Errorf("no key was sent: %w", err)
	}
	return pressHeld([]Key{key}, hold, target.focused, target.tellKeys)
}

// DesktopHold is the desktop holding the focus.
type DesktopHold struct {
	desktop *desktop
	keeper  *PasteTarget // a process without a window that releases keys if this one dies
}

// ShowDesktop gives the desktop itself the focus, so nothing can take a paste.
func ShowDesktop(ctx context.Context) (*DesktopHold, error) {
	keeper, err := startKeeper()
	if err != nil {
		return nil, err
	}
	d, err := takeDesktop(ctx)
	if err != nil {
		return nil, errors.Join(err, keeper.Close())
	}
	return &DesktopHold{desktop: d, keeper: keeper}, nil
}

// RequireFocus fails unless the desktop has the focus now.
func (d *DesktopHold) RequireFocus() error {
	if d == nil || d.desktop == nil {
		return errors.New("desktopinput: the desktop hold is closed")
	}
	return d.desktop.requireFocus()
}

// Watch returns a child of ctx that is cancelled with ErrFocusLost when the desktop loses the focus.
func (d *DesktopHold) Watch(ctx context.Context) (context.Context, context.CancelCauseFunc) {
	held := d.desktop
	return watchFocus(ctx, 2*focusPoll, func() bool { return held != nil && held.requireFocus() == nil })
}

// PressChord presses keys together while the desktop has the focus.
func (d *DesktopHold) PressChord(keys []Key, hold time.Duration) error {
	if err := d.RequireFocus(); err != nil {
		return fmt.Errorf("no key was sent: %w", err)
	}
	_, err := pressHeld(keys, hold, func() bool { return d.desktop.requireFocus() == nil }, d.keeper.tellKeys)
	return err
}

// Close brings the earlier front window back.
func (d *DesktopHold) Close() error {
	if d == nil || d.desktop == nil {
		return nil
	}
	held := d.desktop
	d.desktop = nil
	return errors.Join(held.restore(), d.keeper.Close())
}
