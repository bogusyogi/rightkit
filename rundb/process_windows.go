package rundb

import (
	"errors"

	"golang.org/x/sys/windows"
)

const stillActive = 259

func lookAt(pid int) (int64, ProcessState) {
	h, err := windows.OpenProcess(windows.PROCESS_QUERY_LIMITED_INFORMATION, false, uint32(pid))
	if errors.Is(err, windows.ERROR_INVALID_PARAMETER) {
		return 0, ProcessGone // there is none
	} else if err != nil {
		return 0, ProcessUnknown
	}
	defer windows.CloseHandle(h)
	var code uint32
	if windows.GetExitCodeProcess(h, &code) == nil && code != stillActive {
		return 0, ProcessGone // it ended, and something still holds it
	}
	var began, ended, kernel, user windows.Filetime
	if windows.GetProcessTimes(h, &began, &ended, &kernel, &user) != nil {
		return 0, ProcessRunning
	}
	return began.Nanoseconds(), ProcessRunning
}
