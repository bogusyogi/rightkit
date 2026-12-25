package rundb

import (
	"bytes"
	"errors"
	"fmt"
	"os"
	"strconv"

	"golang.org/x/sys/unix"
)

func lookAt(pid int) (int64, ProcessState) {
	if errors.Is(unix.Kill(pid, 0), unix.ESRCH) {
		return 0, ProcessGone
	}
	raw, err := os.ReadFile(fmt.Sprintf("/proc/%d/stat", pid))
	if err != nil {
		return 0, ProcessRunning
	}
	// The program's name stands in brackets and may hold anything: count from its end.
	field := bytes.Fields(raw[bytes.LastIndexByte(raw, ')')+1:])
	if len(field) < 20 {
		return 0, ProcessRunning
	}
	if string(field[0]) == "Z" {
		return 0, ProcessGone
	}
	start, _ := strconv.ParseInt(string(field[19]), 10, 64)
	return start, ProcessRunning
}
