package rundb

import (
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"errors"
	"fmt"
	"os"
	"strconv"

	"golang.org/x/sys/unix"
)

func lookAt(pid int) (int64, ProcessState) {
	ticks, state := ticksOf(pid)
	return sinceBoot(bootID(), ticks), state
}

func ticksOf(pid int) (int64, ProcessState) {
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
	ticks, _ := strconv.ParseInt(string(field[19]), 10, 64)
	return ticks, ProcessRunning
}

const ofABoot = 1 << 62

// sinceBoot puts a boot of the machine and a start counted from it into one
// number: after a restart another process can have the same number and ticks.
// Without a boot id it is the ticks, which are far smaller than ofABoot.
func sinceBoot(boot string, ticks int64) int64 {
	if boot == "" || ticks == 0 {
		return ticks
	}
	sum := sha256.Sum256(fmt.Appendf(nil, "%s %d", boot, ticks))
	return int64(binary.BigEndian.Uint64(sum[:])>>2) | ofABoot
}

func bootID() string {
	raw, _ := os.ReadFile("/proc/sys/kernel/random/boot_id")
	return string(bytes.TrimSpace(raw))
}

// whenOther judges a start that is not the running process's own. A record that
// was made without a boot id does not say of which boot its ticks are.
func whenOther(pid int, start int64) ProcessState {
	if ticks, _ := ticksOf(pid); start == ticks {
		return ProcessUnknown
	}
	return ProcessGone
}
