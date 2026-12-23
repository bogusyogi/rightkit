//go:build !linux && !darwin && !windows

package e2e

import (
	"errors"
	"os"
)

var errNoPTY = errors.New("no PTY on this platform; the TUI journeys run on Linux and macOS")

func openPTY() (*os.File, *os.File, error) {
	return nil, nil, errNoPTY
}

func setWinsize(file *os.File, rows, cols int) error {
	return errNoPTY
}
