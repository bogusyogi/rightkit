//go:build linux || darwin

package installed

import (
	"errors"
	"fmt"
	"syscall"
)

const hasTerm = true

func send(target int, signal syscall.Signal) error {
	if err := syscall.Kill(target, signal); err != nil && !errors.Is(err, syscall.ESRCH) {
		return err
	}
	return nil
}

// termGroup asks the engine's process group to end. The caller has not reaped
// the leader, so the group id is still its own.
func termGroup(leader uint32) error {
	if leader <= 1 {
		return fmt.Errorf("refusing to signal group %d", leader)
	}
	return send(-int(leader), syscall.SIGTERM)
}

func signalRow(row Row, force bool) error {
	if row.PID <= 1 {
		return fmt.Errorf("refusing to signal PID %d", row.PID)
	}
	if force {
		return send(int(row.PID), syscall.SIGKILL)
	}
	return send(int(row.PID), syscall.SIGTERM)
}
