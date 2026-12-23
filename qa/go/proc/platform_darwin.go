//go:build darwin

package proc

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/binary"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"syscall"
	"time"
	"unsafe"
)

const (
	wNoWait    = 0x20
	maxRSSUnit = 1

	procInfoCallPidRusage = 9
	rusageInfoV2          = 2
	riResidentSizeOffset  = 64
	riPhysFootprintOffset = 72
)

func setParentDeathSignal(attr *syscall.SysProcAttr) { _ = attr }

const groupGuardArg = "--rightkit-qa-group-guard"

func init() {
	if len(os.Args) != 2 || os.Args[1] != groupGuardArg {
		return
	}
	group, err := syscall.Getpgid(0)
	if err != nil || group <= 1 || group != os.Getpid() {
		os.Exit(2)
	}
	parent := os.Getppid()
	control := os.NewFile(3, "parent")
	ready := os.NewFile(4, "ready")
	if parent <= 1 || control == nil || ready == nil {
		os.Exit(2)
	}
	var challenge, reply [20]byte
	binary.BigEndian.PutUint32(challenge[:4], uint32(parent))
	if _, err := rand.Read(challenge[4:]); err != nil {
		os.Exit(2)
	}
	if _, err := ready.Write(challenge[:]); err != nil {
		os.Exit(2)
	}
	if _, err := io.ReadFull(control, reply[:]); err != nil || challenge != reply || os.Getppid() != parent {
		os.Exit(2)
	}
	if _, err := ready.Write([]byte{1}); err != nil {
		os.Exit(2)
	}
	_ = ready.Close()
	_, _ = io.Copy(io.Discard, control)
	_ = syscall.Kill(0, syscall.SIGKILL)
	os.Exit(2)
}

func (c *Child) startProcess(killOnExit bool) error {
	if !killOnExit {
		return c.cmd.Start()
	}
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	control, writer, err := os.Pipe()
	if err != nil {
		return err
	}
	defer control.Close()
	reader, ready, err := os.Pipe()
	if err != nil {
		_ = writer.Close()
		return err
	}
	defer reader.Close()
	defer ready.Close()
	guard := exec.Command(exe, groupGuardArg)
	guard.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	guard.ExtraFiles = []*os.File{control, ready}
	if err := guard.Start(); err != nil {
		_ = writer.Close()
		return fmt.Errorf("launch process group guard: %w", err)
	}
	_ = control.Close()
	_ = ready.Close()
	fail := func(err error) error {
		_ = writer.Close()
		_ = guard.Process.Kill()
		_ = guard.Wait()
		return fmt.Errorf("start protected command: %w", err)
	}
	if err := reader.SetReadDeadline(time.Now().Add(10 * time.Second)); err != nil {
		return fail(err)
	}
	var challenge [20]byte
	if _, err := io.ReadFull(reader, challenge[:]); err != nil {
		return fail(err)
	}
	if binary.BigEndian.Uint32(challenge[:4]) != uint32(os.Getpid()) {
		return fail(fmt.Errorf("guard parent mismatch"))
	}
	if _, err := writer.Write(challenge[:]); err != nil {
		return fail(err)
	}
	var ack [1]byte
	if _, err := io.ReadFull(reader, ack[:]); err != nil {
		return fail(err)
	}
	group, err := syscall.Getpgid(guard.Process.Pid)
	if err != nil || group <= 1 || group != guard.Process.Pid || ack[0] != 1 {
		return fail(fmt.Errorf("guard is not ready in its own process group"))
	}
	c.cmd.SysProcAttr.Pgid = group
	if err := c.cmd.Start(); err != nil {
		return fail(err)
	}
	c.plat.guard, c.plat.writer = guard.Process, writer
	return nil
}

func platformProcessTable() ([]ProcessEntry, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	out, err := exec.CommandContext(ctx, "/bin/ps", "-A", "-ww", "-o", "pid=", "-o", "ppid=", "-o", "pgid=", "-o", "rss=", "-o", "args=").Output()
	if err != nil {
		return nil, fmt.Errorf("ps: %w", err)
	}
	var table []ProcessEntry
	for _, line := range bytes.Split(out, []byte("\n")) {
		fields := strings.Fields(string(line))
		if len(fields) < 4 {
			continue
		}
		pid, err1 := strconv.ParseUint(fields[0], 10, 32)
		ppid, err2 := strconv.ParseUint(fields[1], 10, 32)
		pgid, err3 := strconv.ParseUint(fields[2], 10, 32)
		rss, err4 := strconv.ParseUint(fields[3], 10, 64)
		if err1 != nil || err2 != nil || err3 != nil {
			continue
		}
		entry := ProcessEntry{
			PID:         uint32(pid),
			ParentPID:   uint32(ppid),
			PGID:        uint32(pgid),
			CommandLine: strings.Join(fields[4:], " "),
		}
		if err4 == nil {
			entry.WorkingSetBytes = SomeU64(rss * 1024)
		}
		table = append(table, entry)
	}
	return table, nil
}

func platformProcessUsageOf(pid uint32) (ProcessUsage, error) {
	var info [512]byte
	_, _, errno := syscall.Syscall6(
		syscall.SYS_PROC_INFO,
		procInfoCallPidRusage,
		uintptr(pid),
		rusageInfoV2,
		0,
		uintptr(unsafe.Pointer(&info[0])),
		0,
	)
	if errno != 0 {
		return ProcessUsage{}, fmt.Errorf("proc_pid_rusage %d: %w", pid, errno)
	}
	resident := *(*uint64)(unsafe.Pointer(&info[riResidentSizeOffset]))
	footprint := *(*uint64)(unsafe.Pointer(&info[riPhysFootprintOffset]))
	return ProcessUsage{ResidentBytes: resident, FootprintBytes: footprint}, nil
}
