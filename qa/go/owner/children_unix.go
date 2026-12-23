//go:build unix

package owner

import (
	"os"
	"os/exec"
	"runtime"
	"strconv"
	"strings"
	"syscall"
)

func killPID(pid uint32) error { return syscall.Kill(int(pid), syscall.SIGKILL) }

// descendants reads /proc on Linux and `ps` elsewhere.
func descendants(root uint32) []childProcess {
	var pids []uint32
	parents := map[uint32]uint32{}
	images := map[uint32]string{}
	add := func(pid, ppid int, image string) {
		pids = append(pids, uint32(pid))
		parents[uint32(pid)] = uint32(ppid)
		images[uint32(pid)] = image
	}
	if runtime.GOOS == "linux" {
		entries, err := os.ReadDir("/proc")
		if err != nil {
			return nil
		}
		for _, e := range entries {
			pid, err := strconv.Atoi(e.Name())
			if err != nil {
				continue
			}
			raw, err := os.ReadFile("/proc/" + e.Name() + "/stat")
			if err != nil {
				continue
			}
			text := string(raw)
			open, closeIdx := strings.Index(text, "("), strings.LastIndex(text, ")")
			if open < 0 || closeIdx < open {
				continue
			}
			fields := strings.Fields(text[closeIdx+1:])
			if len(fields) < 2 {
				continue
			}
			ppid, _ := strconv.Atoi(fields[1])
			add(pid, ppid, text[open+1:closeIdx])
		}
		return descendantsOf(root, pids, parents, images)
	}
	out, err := exec.Command("ps", "-ax", "-o", "pid=,ppid=,command=").Output()
	if err != nil {
		return nil
	}
	for _, line := range strings.Split(string(out), "\n") {
		fields := strings.Fields(line)
		if len(fields) < 3 {
			continue
		}
		pid, err1 := strconv.Atoi(fields[0])
		ppid, err2 := strconv.Atoi(fields[1])
		if err1 != nil || err2 != nil {
			continue
		}
		add(pid, ppid, fields[2])
	}
	return descendantsOf(root, pids, parents, images)
}
