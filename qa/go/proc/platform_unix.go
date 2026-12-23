//go:build linux || darwin

package proc

import (
	"errors"
	"os"
	"syscall"
	"time"
	"unsafe"
)

const (
	pPID     = 1
	wNoHang  = 0x1
	wExited  = 0x4
	waitStep = 10 * time.Millisecond
)

type platformChild struct {
	guard  *os.Process
	writer *os.File
}

func (c *Child) groupID() uint32 {
	if c.plat.guard != nil {
		return uint32(c.plat.guard.Pid)
	}
	return c.pid
}

// PlainSysProcAttr is the process attribute of an uncontained command.
func PlainSysProcAttr() *syscall.SysProcAttr { return nil }

func ownedSysProcAttr(killOnParentExit bool) *syscall.SysProcAttr {
	attr := &syscall.SysProcAttr{Setpgid: true}
	if killOnParentExit {
		setParentDeathSignal(attr)
	}
	return attr
}

func (c *Child) afterStart(killOnParentExit bool) error {
	_ = killOnParentExit
	return nil
}

func exitedNoReap(pid uint32) (bool, error) {
	for {
		var info [256]byte
		_, _, errno := syscall.Syscall6(
			syscall.SYS_WAITID,
			pPID,
			uintptr(pid),
			uintptr(unsafe.Pointer(&info[0])),
			uintptr(wExited|wNoHang|wNoWait),
			0,
			0,
		)
		if errno == syscall.EINTR {
			continue
		}
		if errno != 0 {
			return false, errno
		}
		signo := *(*int32)(unsafe.Pointer(&info[0]))
		return signo == int32(syscall.SIGCHLD), nil
	}
}

func (c *Child) platformWaitExited(limit time.Duration) (bool, error) {
	deadline := time.Now().Add(limit)
	for {
		exited, err := exitedNoReap(c.pid)
		if err != nil {
			return false, err
		}
		if exited {
			return true, nil
		}
		now := time.Now()
		if !now.Before(deadline) {
			return false, nil
		}
		step := waitStep
		if left := deadline.Sub(now); left < step {
			step = left
		}
		time.Sleep(step)
	}
}

func (c *Child) platformTreeMembers() ([]uint32, error) {
	table, err := platformProcessTable()
	if err != nil {
		return nil, err
	}
	var pids []uint32
	for _, e := range table {
		if e.PGID == c.groupID() && e.PID != c.pid && e.PID != c.groupID() {
			pids = append(pids, e.PID)
		}
	}
	if !c.isReaped() {
		pids = append(pids, DescendantsOf(table, c.pid)...)
	}
	return pids, nil
}

func (c *Child) platformForceKill() error {
	err := syscall.Kill(-int(c.groupID()), syscall.SIGKILL)
	// macOS answers this for a group of which only the exited, uncollected child is left.
	if errors.Is(err, syscall.EPERM) && c.aloneAndExited() {
		return nil
	}
	if err != nil && !errors.Is(err, syscall.ESRCH) {
		return err
	}
	return nil
}

// aloneAndExited reports an exited, uncollected child whose group has no other member. The caller
// holds the lock.
func (c *Child) aloneAndExited() bool {
	exited, err := exitedNoReap(c.pid)
	if err != nil || !exited {
		return false
	}
	table, err := platformProcessTable()
	if err != nil {
		return false
	}
	for _, e := range table {
		if e.PGID == c.groupID() && e.PID != c.pid {
			return false
		}
	}
	return true
}

func (c *Child) platformMaxRSS(state *os.ProcessState) OptU64 {
	if state == nil {
		return OptU64{}
	}
	usage, ok := state.SysUsage().(*syscall.Rusage)
	if !ok || usage.Maxrss <= 0 {
		return OptU64{}
	}
	return SomeU64(uint64(usage.Maxrss) * maxRSSUnit)
}

func (c *Child) platformRelease() {
	if c.plat.guard != nil {
		_ = c.plat.writer.Close()
		_, _ = c.plat.guard.Wait()
	}
}

// IsBrokenPipe reports a write to a pipe whose reader is gone.
func IsBrokenPipe(err error) bool {
	return errors.Is(err, syscall.EPIPE)
}
