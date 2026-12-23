//go:build windows

package owner

import (
	"os/exec"
	"strconv"
	"strings"
	"syscall"
)

func hidden(name string, args ...string) *exec.Cmd {
	cmd := exec.Command(name, args...)
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: createNoWindow}
	return cmd
}

func killPID(pid uint32) error { return hidden("taskkill.exe", "/PID", itoa(pid), "/F").Run() }

func descendants(root uint32) []childProcess {
	out, err := hidden("wmic", "process", "get", "ProcessId,ParentProcessId,Name", "/format:csv").Output()
	if err != nil {
		return nil
	}
	var pids []uint32
	parents := map[uint32]uint32{}
	images := map[uint32]string{}
	for _, line := range strings.Split(string(out), "\n") {
		cols := strings.Split(strings.TrimSpace(line), ",")
		if len(cols) < 4 {
			continue
		}
		ppid, err1 := strconv.ParseUint(cols[2], 10, 32)
		pid, err2 := strconv.ParseUint(cols[3], 10, 32)
		if err1 != nil || err2 != nil {
			continue
		}
		pids = append(pids, uint32(pid))
		parents[uint32(pid)] = uint32(ppid)
		images[uint32(pid)] = cols[1]
	}
	return descendantsOf(root, pids, parents, images)
}
