//go:build !windows && !darwin

package desktopcapture

import "errors"

var errPlatform = errors.New("desktop capture needs macOS or Windows")

// PointerPosition has no reading on this platform.
func PointerPosition() (float64, float64, bool) { return 0, 0, false }

// MovePointer has no pointer to move on this platform.
func MovePointer(_, _ float64) error {
	return errors.New("pointer control needs macOS or Windows")
}

func grabOnce(*Grabber, string) ([]string, error) { return nil, errPlatform }

// Sequence has no capture on this platform.
func Sequence(*Grabber, string, uint64, uint64, uint32, func() error) (*SeqResult, error) {
	return nil, errPlatform
}
