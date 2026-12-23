//go:build linux

package agentkit

import (
	"os"
	"path/filepath"
	"strconv"
	"strings"
)

const clockTicks = 100

func listPIDs() []int {
	entries, _ := os.ReadDir("/proc")
	var pids []int
	for _, entry := range entries {
		if pid, err := strconv.Atoi(entry.Name()); err == nil {
			pids = append(pids, pid)
		}
	}
	return pids
}

func procInfo(pid int) (ProcSample, bool) {
	stat, err := os.ReadFile("/proc/" + strconv.Itoa(pid) + "/stat")
	if err != nil || len(stat) == 0 {
		return ProcSample{}, false
	}
	text := string(stat)
	closing := strings.LastIndex(text, ")")
	if closing < 0 {
		return ProcSample{}, false
	}
	fields := strings.Fields(text[closing+1:])
	if len(fields) < 22 {
		return ProcSample{}, false
	}
	integer := func(i int) int {
		value, _ := strconv.Atoi(fields[i])
		return value
	}
	cmdline, _ := os.ReadFile("/proc/" + strconv.Itoa(pid) + "/cmdline")
	command := strings.Split(string(cmdline), "\x00")
	fds := -1
	if entries, err := os.ReadDir("/proc/" + strconv.Itoa(pid) + "/fd"); err == nil {
		fds = len(entries)
	}
	argv0 := ""
	if len(command) > 0 && command[0] != "" {
		argv0 = filepath.Base(command[0])
	}
	return ProcSample{PID: pid, PPID: integer(1), State: fields[0],
		CPUSecs: float64(integer(11)+integer(12)) / clockTicks, Threads: integer(17),
		RSSMB: round(float64(integer(21)*os.Getpagesize())/1048576, 2), FDs: fds, Argv0: argv0, Role: processRole(command)}, true
}
