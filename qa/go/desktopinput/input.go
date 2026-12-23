package desktopinput

import (
	"context"
	"errors"
	"fmt"
	"time"
)

const defaultHold = 80 * time.Millisecond

// pressHeld presses keys in order, holds them while focused stays true and releases them in reverse
// order, also after an error or a panic. up is the moment just before the release.
func pressHeld(keys []Key, hold time.Duration, focused func() bool) (up time.Time, err error) {
	if len(keys) == 0 {
		return up, errors.New("desktopinput: no key to press")
	}
	if hold <= 0 {
		hold = defaultHold
	}
	press, release, err := keyEvents(keys)
	if err != nil {
		return up, err
	}
	released := false
	letGo := func() {
		if released {
			return
		}
		released = true
		up = time.Now()
		if releaseErr := release(); releaseErr != nil {
			err = errors.Join(err, fmt.Errorf("desktopinput: release the keys: %w", releaseErr))
		}
	}
	defer letGo()
	if err = press(); err != nil {
		err = fmt.Errorf("desktopinput: press the keys: %w", err)
	} else {
		err = holdFocused(hold, focused)
	}
	letGo()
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
	_, err := pressHeld(keys, hold, target.focused)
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
	return pressHeld([]Key{key}, hold, target.focused)
}

// DesktopHold is the desktop holding the focus.
type DesktopHold struct{ desktop *desktop }

// ShowDesktop gives the desktop itself the focus, so nothing can take a paste.
func ShowDesktop(ctx context.Context) (*DesktopHold, error) {
	d, err := takeDesktop(ctx)
	if err != nil {
		return nil, err
	}
	return &DesktopHold{desktop: d}, nil
}

// RequireFocus fails unless the desktop has the focus now.
func (d *DesktopHold) RequireFocus() error {
	if d == nil || d.desktop == nil {
		return errors.New("desktopinput: the desktop hold is closed")
	}
	return d.desktop.requireFocus()
}

// PressChord presses keys together while the desktop has the focus.
func (d *DesktopHold) PressChord(keys []Key, hold time.Duration) error {
	if err := d.RequireFocus(); err != nil {
		return fmt.Errorf("no key was sent: %w", err)
	}
	_, err := pressHeld(keys, hold, func() bool { return d.desktop.requireFocus() == nil })
	return err
}

// Close brings the earlier front window back.
func (d *DesktopHold) Close() error {
	if d == nil || d.desktop == nil {
		return nil
	}
	held := d.desktop
	d.desktop = nil
	return held.restore()
}
