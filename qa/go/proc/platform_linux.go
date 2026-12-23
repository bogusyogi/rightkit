//go:build linux

package proc

import (
	"bytes"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
)

const (
	wNoWait    = 0x1000000
	maxRSSUnit = 1024
)

func (c *Child) startProcess(_ bool) error { return c.cmd.Start() }

func setParentDeathSignal(attr *syscall.SysProcAttr) {
	attr.Pdeathsig = syscall.SIGTERM
}

func statFields(pid string) (uint32, uint32, bool) {
	raw, err := os.ReadFile(filepath.Join("/proc", pid, "stat"))
	if err != nil {
		return 0, 0, false
	}
	end := bytes.LastIndexByte(raw, ')')
	if end < 0 {
		return 0, 0, false
	}
	fields := strings.Fields(string(raw[end+1:]))
	if len(fields) < 3 {
		return 0, 0, false
	}
	ppid, err1 := strconv.ParseUint(fields[1], 10, 32)
	pgrp, err2 := strconv.ParseUint(fields[2], 10, 32)
	if err1 != nil || err2 != nil {
		return 0, 0, false
	}
	return uint32(ppid), uint32(pgrp), true
}

func residentOf(pid string) (uint64, bool) {
	raw, err := os.ReadFile(filepath.Join("/proc", pid, "statm"))
	if err != nil {
		return 0, false
	}
	fields := strings.Fields(string(raw))
	if len(fields) < 2 {
		return 0, false
	}
	pages, err := strconv.ParseUint(fields[1], 10, 64)
	if err != nil {
		return 0, false
	}
	return pages * uint64(os.Getpagesize()), true
}

func platformProcessTable() ([]ProcessEntry, error) {
	dirs, err := os.ReadDir("/proc")
	if err != nil {
		return nil, err
	}
	var table []ProcessEntry
	for _, d := range dirs {
		pid64, err := strconv.ParseUint(d.Name(), 10, 32)
		if err != nil {
			continue
		}
		ppid, pgrp, ok := statFields(d.Name())
		if !ok {
			continue
		}
		entry := ProcessEntry{PID: uint32(pid64), ParentPID: ppid, PGID: pgrp}
		if raw, err := os.ReadFile(filepath.Join("/proc", d.Name(), "cmdline")); err == nil {
			parts := strings.Split(strings.TrimRight(string(raw), "\x00"), "\x00")
			entry.CommandLine = strings.TrimSpace(strings.Join(parts, " "))
		}
		if rss, ok := residentOf(d.Name()); ok {
			entry.WorkingSetBytes = SomeU64(rss)
		}
		table = append(table, entry)
	}
	return table, nil
}

func platformProcessUsageOf(pid uint32) (ProcessUsage, error) {
	rss, ok := residentOf(strconv.FormatUint(uint64(pid), 10))
	if !ok {
		return ProcessUsage{}, fmt.Errorf("read /proc/%d/statm", pid)
	}
	return ProcessUsage{ResidentBytes: rss, FootprintBytes: rss}, nil
}
