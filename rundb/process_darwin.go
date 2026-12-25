package rundb

import (
	"errors"

	"golang.org/x/sys/unix"
)

const zombie = 5 // SZOMB in sys/proc.h

func lookAt(pid int) (int64, ProcessState) {
	if errors.Is(unix.Kill(pid, 0), unix.ESRCH) {
		return 0, ProcessGone
	}
	info, err := unix.SysctlKinfoProc("kern.proc.pid", pid)
	if err != nil {
		return 0, ProcessRunning
	}
	if info.Proc.P_stat == zombie {
		return 0, ProcessGone
	}
	return info.Proc.P_starttime.Nano(), ProcessRunning
}
