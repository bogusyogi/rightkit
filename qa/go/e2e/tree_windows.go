//go:build windows

package e2e

import (
	"errors"
	"fmt"
	"io"
	"os/exec"
	"syscall"
	"time"
	"unsafe"
)

const (
	createSuspended               = 0x00000004
	jobBasicAccountingInformation = 1
	jobBasicLimitInformation      = 2
	jobAssociateCompletionPort    = 7
	jobLimitBreakawayOK           = 0x00000800
	jobCompletionWaitMilliseconds = 250
)

var (
	procCreateJobObject           = kernel32.NewProc("CreateJobObjectW")
	procAssignProcessToJobObject  = kernel32.NewProc("AssignProcessToJobObject")
	procSetInformationJobObject   = kernel32.NewProc("SetInformationJobObject")
	procQueryInformationJobObject = kernel32.NewProc("QueryInformationJobObject")
	procTerminateJobObject        = kernel32.NewProc("TerminateJobObject")
	procResumeThread              = kernel32.NewProc("ResumeThread")
	procGetQueuedCompletionStatus = kernel32.NewProc("GetQueuedCompletionStatus")
)

type jobAccounting struct {
	totalUserTime, totalKernelTime, periodUserTime, periodKernelTime int64
	pageFaults, totalProcesses, activeProcesses, terminatedProcesses uint32
}

type jobBasicLimit struct {
	processUserTime, jobUserTime   int64
	limitFlags                     uint32
	minWorkingSet, maxWorkingSet   uintptr
	activeProcessLimit             uint32
	affinity                       uintptr
	priorityClass, schedulingClass uint32
}

type jobCompletionPort struct {
	key  uintptr
	port syscall.Handle
}

type processTree struct {
	job  syscall.Handle
	port syscall.Handle
}

func init() {
	spawnTree = spawnConPTYTree
}

func newProcessTree() (*processTree, error) {
	job, _, err := procCreateJobObject.Call(0, 0)
	if job == 0 {
		return nil, fmt.Errorf("CreateJobObject: %w", err)
	}
	port, err := syscall.CreateIoCompletionPort(syscall.InvalidHandle, 0, 0, 1)
	if err != nil {
		syscall.CloseHandle(syscall.Handle(job))
		return nil, fmt.Errorf("CreateIoCompletionPort: %w", err)
	}
	tree := &processTree{job: syscall.Handle(job), port: port}
	limit := jobBasicLimit{limitFlags: jobLimitBreakawayOK}
	association := jobCompletionPort{key: job, port: port}
	if ok, _, err := procSetInformationJobObject.Call(job, jobBasicLimitInformation, uintptr(unsafe.Pointer(&limit)), unsafe.Sizeof(limit)); ok == 0 {
		tree.release()
		return nil, fmt.Errorf("SetInformationJobObject limits: %w", err)
	}
	if ok, _, err := procSetInformationJobObject.Call(job, jobAssociateCompletionPort, uintptr(unsafe.Pointer(&association)), unsafe.Sizeof(association)); ok == 0 {
		tree.release()
		return nil, fmt.Errorf("SetInformationJobObject completion port: %w", err)
	}
	return tree, nil
}

func (p *processTree) release() {
	syscall.CloseHandle(p.job)
	syscall.CloseHandle(p.port)
}

func (p *processTree) active() (uint32, error) {
	var info jobAccounting
	if ok, _, err := procQueryInformationJobObject.Call(uintptr(p.job), jobBasicAccountingInformation, uintptr(unsafe.Pointer(&info)), unsafe.Sizeof(info), 0); ok == 0 {
		return 0, fmt.Errorf("QueryInformationJobObject: %w", err)
	}
	return info.activeProcesses, nil
}

func (p *processTree) waitEmpty(limit time.Duration) (bool, error) {
	deadline := time.Now().Add(limit)
	for {
		active, err := p.active()
		if err != nil || active == 0 {
			return err == nil, err
		}
		if !time.Now().Before(deadline) {
			return false, nil
		}
		var message uint32
		var key, overlapped uintptr
		procGetQueuedCompletionStatus.Call(uintptr(p.port), uintptr(unsafe.Pointer(&message)), uintptr(unsafe.Pointer(&key)), uintptr(unsafe.Pointer(&overlapped)), jobCompletionWaitMilliseconds)
	}
}

func (p *processTree) end(grace time.Duration) error {
	defer p.release()
	empty, err := p.waitEmpty(grace)
	if err != nil || empty {
		return err
	}
	if ok, _, err := procTerminateJobObject.Call(uintptr(p.job), 1); ok == 0 {
		return fmt.Errorf("TerminateJobObject: %w", err)
	}
	empty, err = p.waitEmpty(30 * time.Second)
	if err == nil && !empty {
		err = errors.New("the terminal's processes did not exit after TerminateJobObject")
	}
	return err
}

func spawnConPTYTree(cmd *exec.Cmd, rows, cols int) (io.ReadWriteCloser, func() int, func(time.Duration) error, error) {
	tree, err := newProcessTree()
	if err != nil {
		return nil, nil, nil, err
	}
	console, err := newConPTY(rows, cols)
	if err != nil {
		tree.release()
		return nil, nil, nil, err
	}
	process, err := createAttached(cmd, console.console, func(started, thread syscall.Handle) error {
		if ok, _, err := procAssignProcessToJobObject.Call(uintptr(tree.job), uintptr(started)); ok == 0 {
			return fmt.Errorf("AssignProcessToJobObject: %w", err)
		}
		if previous, _, err := procResumeThread.Call(uintptr(thread)); uint32(previous) == 0xffffffff {
			return fmt.Errorf("ResumeThread: %w", err)
		}
		return nil
	})
	if err != nil {
		console.abort()
		tree.release()
		return nil, nil, nil, err
	}
	console.releaseChildEnds()
	cmd.Process = process
	wait := func() int {
		state, err := process.Wait()
		console.hangup()
		if err != nil {
			return -1
		}
		return state.ExitCode()
	}
	return console, wait, tree.end, nil
}
