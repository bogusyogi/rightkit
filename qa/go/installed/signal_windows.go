//go:build windows

package installed

import (
	"errors"
	"fmt"
	"syscall"

	"github.com/bogusyogi/rightkit/qa/go/proc"
)

// Windows has no TERM; the KILL step ends the engine's job.
const hasTerm = false

const (
	processTerminate      = 0x0001
	errorInvalidParameter = syscall.Errno(87)
)

func termGroup(uint32) error { return nil }

// signalRow ends the process through a handle whose creation time it has
// checked, so a reused id cannot be hit.
func signalRow(row Row, _ bool) error {
	if row.Created == 0 {
		return fmt.Errorf("PID %d has no creation time: not ended", row.PID)
	}
	h, err := syscall.OpenProcess(processTerminate|proc.ProcessQueryLimitedInformation, false, row.PID)
	if errors.Is(err, errorInvalidParameter) {
		return nil
	}
	if err != nil {
		return err
	}
	defer syscall.CloseHandle(h)
	created, err := proc.CreationTicks(h)
	if err != nil {
		return err
	}
	if created != row.Created {
		return nil
	}
	return syscall.TerminateProcess(h, 1)
}
