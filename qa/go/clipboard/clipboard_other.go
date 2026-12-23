//go:build !darwin

package clipboard

import "errors"

var errBlocked = errors.New("BLOCKED: the clipboard is wired for macOS only; this journey cannot cover this system")

// Read answers BLOCKED on this system.
func Read() (string, error) { return "", errBlocked }

// Write answers BLOCKED on this system.
func Write(string) error { return errBlocked }
