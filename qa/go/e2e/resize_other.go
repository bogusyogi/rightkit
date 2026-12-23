//go:build !linux && !darwin

package e2e

import "errors"

func ResizeTerminal(pid, rows, cols int) error {
	return errors.New("no PTY on this platform")
}
