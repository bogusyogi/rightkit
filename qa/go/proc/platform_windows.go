//go:build windows

package proc

import (
	"encoding/binary"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"syscall"
	"time"
	"unsafe"
)

var (
	kernel32                      = syscall.NewLazyDLL("kernel32.dll")
	ntdll                         = syscall.NewLazyDLL("ntdll.dll")
	procCreateJobObjectW          = kernel32.NewProc("CreateJobObjectW")
	procSetInformationJobObject   = kernel32.NewProc("SetInformationJobObject")
	procAssignProcessToJobObject  = kernel32.NewProc("AssignProcessToJobObject")
	procTerminateJobObject        = kernel32.NewProc("TerminateJobObject")
	procQueryInformationJobObject = kernel32.NewProc("QueryInformationJobObject")
	procK32GetProcessMemoryInfo   = kernel32.NewProc("K32GetProcessMemoryInfo")
	procNtResumeProcess           = ntdll.NewProc("NtResumeProcess")
	procNtQueryInformationProcess = ntdll.NewProc("NtQueryInformationProcess")
)

const (
	createSuspended = 0x00000004
	createNoWindow  = 0x08000000

	processTerminate        = 0x0001
	processVMRead           = 0x0010
	processSetQuota         = 0x0100
	processQueryInformation = 0x0400
	processSuspendResume    = 0x0800
	// ProcessQueryLimitedInformation is the least access that reads a process.
	ProcessQueryLimitedInformation = 0x1000
	// Synchronize is the access that lets a caller wait on a process.
	Synchronize = 0x00100000

	jobObjectBasicProcessIDList        = 3
	jobObjectExtendedLimitInformation  = 9
	jobObjectLimitKillOnJobClose       = 0x00002000
	processCommandLineInformationClass = 60
	statusInfoLengthMismatch           = 0xC0000004
	errorNoData                        = syscall.Errno(232)
)

type jobBasicLimitInformation struct {
	PerProcessUserTimeLimit int64
	PerJobUserTimeLimit     int64
	LimitFlags              uint32
	MinimumWorkingSetSize   uintptr
	MaximumWorkingSetSize   uintptr
	ActiveProcessLimit      uint32
	Affinity                uintptr
	PriorityClass           uint32
	SchedulingClass         uint32
}

type ioCounters struct {
	ReadOperationCount  uint64
	WriteOperationCount uint64
	OtherOperationCount uint64
	ReadTransferCount   uint64
	WriteTransferCount  uint64
	OtherTransferCount  uint64
}

type jobExtendedLimitInformation struct {
	BasicLimitInformation jobBasicLimitInformation
	IoInfo                ioCounters
	ProcessMemoryLimit    uintptr
	JobMemoryLimit        uintptr
	PeakProcessMemoryUsed uintptr
	PeakJobMemoryUsed     uintptr
}

type processMemoryCountersEx struct {
	CB                         uint32
	PageFaultCount             uint32
	PeakWorkingSetSize         uintptr
	WorkingSetSize             uintptr
	QuotaPeakPagedPoolUsage    uintptr
	QuotaPagedPoolUsage        uintptr
	QuotaPeakNonPagedPoolUsage uintptr
	QuotaNonPagedPoolUsage     uintptr
	PagefileUsage              uintptr
	PeakPagefileUsage          uintptr
	PrivateUsage               uintptr
}

type platformChild struct {
	process syscall.Handle
	job     syscall.Handle
	created int64
}

// PlainSysProcAttr is the process attribute of an uncontained command.
func PlainSysProcAttr() *syscall.SysProcAttr {
	return &syscall.SysProcAttr{CreationFlags: createNoWindow}
}

func (c *Child) startProcess(_ bool) error { return c.cmd.Start() }

func ownedSysProcAttr(killOnParentExit bool) *syscall.SysProcAttr {
	_ = killOnParentExit
	return &syscall.SysProcAttr{CreationFlags: createNoWindow | createSuspended}
}

func filetimeTicks(ft syscall.Filetime) int64 {
	return int64(ft.HighDateTime)<<32 | int64(ft.LowDateTime)
}

// CreationTicks is the creation time of an open process.
func CreationTicks(h syscall.Handle) (int64, error) {
	var creation, exit, kernel, user syscall.Filetime
	if err := syscall.GetProcessTimes(h, &creation, &exit, &kernel, &user); err != nil {
		return 0, err
	}
	return filetimeTicks(creation), nil
}

func (c *Child) afterStart(killOnParentExit bool) error {
	access := uint32(processTerminate | processVMRead | processSetQuota | processQueryInformation |
		processSuspendResume | ProcessQueryLimitedInformation | Synchronize)
	h, err := syscall.OpenProcess(access, false, c.pid)
	if err != nil {
		return fmt.Errorf("OpenProcess: %w", err)
	}
	c.plat.process = h
	if created, err := CreationTicks(h); err == nil {
		c.plat.created = created
	}
	r, _, callErr := procCreateJobObjectW.Call(0, 0)
	if r == 0 {
		c.platformRelease()
		return fmt.Errorf("CreateJobObjectW: %w", callErr)
	}
	c.plat.job = syscall.Handle(r)
	if killOnParentExit {
		var info jobExtendedLimitInformation
		info.BasicLimitInformation.LimitFlags = jobObjectLimitKillOnJobClose
		r, _, callErr = procSetInformationJobObject.Call(
			uintptr(c.plat.job),
			jobObjectExtendedLimitInformation,
			uintptr(unsafe.Pointer(&info)),
			unsafe.Sizeof(info),
		)
		if r == 0 {
			c.platformRelease()
			return fmt.Errorf("SetInformationJobObject: %w", callErr)
		}
	}
	r, _, callErr = procAssignProcessToJobObject.Call(uintptr(c.plat.job), uintptr(h))
	if r == 0 {
		c.platformRelease()
		return fmt.Errorf("AssignProcessToJobObject: %w", callErr)
	}
	status, _, _ := procNtResumeProcess.Call(uintptr(h))
	if status != 0 {
		c.platformRelease()
		return fmt.Errorf("NtResumeProcess: NTSTATUS 0x%08x", uint32(status))
	}
	return nil
}

// StartKilledWithParent starts cmd in a job that ends it, and every process it starts, when this
// process ends however it ends. The caller keeps cmd to wait on it, and calls release, which also
// ends what is left in the job, when it has stopped the program itself.
func StartKilledWithParent(cmd *exec.Cmd) (release func(), err error) {
	if cmd.SysProcAttr == nil {
		cmd.SysProcAttr = &syscall.SysProcAttr{}
	}
	// Suspended until it is in the job, so nothing it starts is left outside.
	cmd.SysProcAttr.CreationFlags |= createSuspended
	if err := cmd.Start(); err != nil {
		return nil, err
	}
	c := &Child{cmd: cmd, pid: uint32(cmd.Process.Pid)}
	if err := c.afterStart(true); err != nil {
		_ = cmd.Process.Kill()
		_, _ = cmd.Process.Wait()
		return nil, fmt.Errorf("contain pid %d: %w", c.pid, err)
	}
	return c.platformRelease, nil
}

func (c *Child) platformWaitExited(limit time.Duration) (bool, error) {
	ms := limit.Milliseconds()
	if ms < 0 {
		ms = 0
	}
	if ms >= int64(syscall.INFINITE) {
		ms = int64(syscall.INFINITE) - 1
	}
	event, err := syscall.WaitForSingleObject(c.plat.process, uint32(ms))
	switch event {
	case syscall.WAIT_OBJECT_0:
		return true, nil
	case syscall.WAIT_TIMEOUT:
		return false, nil
	}
	if err == nil {
		err = fmt.Errorf("WaitForSingleObject returned %d", event)
	}
	return false, err
}

func (c *Child) jobProcessIDs() ([]uint32, error) {
	if c.plat.job == 0 {
		return nil, nil
	}
	ptr := int(unsafe.Sizeof(uintptr(0)))
	for capacity := 64; ; capacity *= 4 {
		buf := make([]byte, 8+capacity*ptr)
		var returned uint32
		r, _, callErr := procQueryInformationJobObject.Call(
			uintptr(c.plat.job),
			jobObjectBasicProcessIDList,
			uintptr(unsafe.Pointer(&buf[0])),
			uintptr(len(buf)),
			uintptr(unsafe.Pointer(&returned)),
		)
		assigned := binary.LittleEndian.Uint32(buf[0:4])
		listed := binary.LittleEndian.Uint32(buf[4:8])
		if r == 0 {
			if errors.Is(callErr, syscall.ERROR_MORE_DATA) && capacity < 1<<16 {
				continue
			}
			return nil, fmt.Errorf("QueryInformationJobObject: %w", callErr)
		}
		if listed < assigned && capacity < 1<<16 {
			continue
		}
		pids := make([]uint32, 0, listed)
		for i := 0; i < int(listed); i++ {
			at := 8 + i*ptr
			var pid uint64
			if ptr == 8 {
				pid = binary.LittleEndian.Uint64(buf[at : at+8])
			} else {
				pid = uint64(binary.LittleEndian.Uint32(buf[at : at+4]))
			}
			pids = append(pids, uint32(pid))
		}
		return pids, nil
	}
}

func (c *Child) leaderRunning() bool {
	if c.plat.process == 0 {
		return false
	}
	event, _ := syscall.WaitForSingleObject(c.plat.process, 0)
	return event == syscall.WAIT_TIMEOUT
}

func (c *Child) platformTreeMembers() ([]uint32, error) {
	pids, err := c.jobProcessIDs()
	if err != nil {
		return nil, err
	}
	table, tableErr := platformProcessTable()
	if !c.isReaped() && tableErr == nil {
		for _, pid := range DescendantsOf(table, c.pid) {
			if startedAfter(pid, c.plat.created) {
				pids = append(pids, pid)
			}
		}
	}
	if len(pids) == 0 || tableErr != nil || len(table) == 0 {
		return pids, nil
	}
	byPid := map[uint32]ProcessEntry{}
	for _, e := range table {
		byPid[e.PID] = e
	}
	names := imageNames()
	kept := pids[:0]
	for _, pid := range pids {
		entry, listed := byPid[pid]
		if !listed {
			continue
		}
		if entry.ParentPID == c.pid && equalFoldASCII(names[pid], "conhost.exe") {
			continue
		}
		kept = append(kept, pid)
	}
	return kept, nil
}

func equalFoldASCII(a, b string) bool { return ASCIILower(a) == ASCIILower(b) }

func startedAfter(pid uint32, leaderCreated int64) bool {
	h, err := syscall.OpenProcess(ProcessQueryLimitedInformation, false, pid)
	if err != nil {
		return false
	}
	defer syscall.CloseHandle(h)
	created, err := CreationTicks(h)
	return err == nil && created >= leaderCreated
}

func (c *Child) platformForceKill() error {
	if c.plat.job == 0 {
		return c.cmd.Process.Kill()
	}
	r, _, callErr := procTerminateJobObject.Call(uintptr(c.plat.job), 1)
	if r == 0 {
		return fmt.Errorf("TerminateJobObject: %w", callErr)
	}
	return nil
}

func (c *Child) platformMaxRSS(state *os.ProcessState) OptU64 {
	_ = state
	if c.plat.process == 0 {
		return OptU64{}
	}
	counters, err := memoryCounters(c.plat.process)
	if err != nil || counters.PeakWorkingSetSize == 0 {
		return OptU64{}
	}
	return SomeU64(uint64(counters.PeakWorkingSetSize))
}

func (c *Child) platformRelease() {
	if c.plat.job != 0 {
		_ = syscall.CloseHandle(c.plat.job)
		c.plat.job = 0
	}
	if c.plat.process != 0 {
		_ = syscall.CloseHandle(c.plat.process)
		c.plat.process = 0
	}
}

func memoryCounters(h syscall.Handle) (processMemoryCountersEx, error) {
	var counters processMemoryCountersEx
	counters.CB = uint32(unsafe.Sizeof(counters))
	r, _, callErr := procK32GetProcessMemoryInfo.Call(uintptr(h), uintptr(unsafe.Pointer(&counters)), uintptr(counters.CB))
	if r == 0 {
		return counters, fmt.Errorf("K32GetProcessMemoryInfo: %w", callErr)
	}
	return counters, nil
}

// IsBrokenPipe reports a write to a pipe whose reader is gone.
func IsBrokenPipe(err error) bool {
	return errors.Is(err, syscall.ERROR_BROKEN_PIPE) || errors.Is(err, errorNoData) || errors.Is(err, syscall.EPIPE)
}

func toolhelpEntries() ([]syscall.ProcessEntry32, error) {
	snap, err := syscall.CreateToolhelp32Snapshot(syscall.TH32CS_SNAPPROCESS, 0)
	if err != nil {
		return nil, fmt.Errorf("CreateToolhelp32Snapshot: %w", err)
	}
	defer syscall.CloseHandle(snap)
	var entries []syscall.ProcessEntry32
	var entry syscall.ProcessEntry32
	entry.Size = uint32(unsafe.Sizeof(entry))
	if err := syscall.Process32First(snap, &entry); err != nil {
		return nil, fmt.Errorf("Process32First: %w", err)
	}
	for {
		entries = append(entries, entry)
		entry = syscall.ProcessEntry32{Size: uint32(unsafe.Sizeof(entry))}
		if err := syscall.Process32Next(snap, &entry); err != nil {
			if errors.Is(err, syscall.ERROR_NO_MORE_FILES) {
				return entries, nil
			}
			return nil, fmt.Errorf("Process32Next: %w", err)
		}
	}
}

func imageNames() map[uint32]string {
	names := map[uint32]string{}
	entries, err := toolhelpEntries()
	if err != nil {
		return names
	}
	for _, e := range entries {
		names[e.ProcessID] = syscall.UTF16ToString(e.ExeFile[:])
	}
	return names
}

func commandLineOf(pid uint32) string {
	h, err := syscall.OpenProcess(ProcessQueryLimitedInformation, false, pid)
	if err != nil {
		return ""
	}
	defer syscall.CloseHandle(h)
	size := uint32(4096)
	for attempt := 0; attempt < 4; attempt++ {
		buf := make([]byte, size)
		var returned uint32
		status, _, _ := procNtQueryInformationProcess.Call(
			uintptr(h),
			processCommandLineInformationClass,
			uintptr(unsafe.Pointer(&buf[0])),
			uintptr(size),
			uintptr(unsafe.Pointer(&returned)),
		)
		if uint32(status) == statusInfoLengthMismatch && returned > size {
			size = returned
			continue
		}
		if status != 0 {
			return ""
		}
		length := int(binary.LittleEndian.Uint16(buf[0:2])) / 2
		if length == 0 {
			return ""
		}
		type unicodeString struct {
			Length        uint16
			MaximumLength uint16
			Buffer        *uint16
		}
		us := (*unicodeString)(unsafe.Pointer(&buf[0]))
		chars := unsafe.Slice(us.Buffer, length)
		return syscall.UTF16ToString(chars)
	}
	return ""
}

func platformProcessTable() ([]ProcessEntry, error) {
	entries, err := toolhelpEntries()
	if err != nil {
		return nil, err
	}
	table := make([]ProcessEntry, 0, len(entries))
	for _, e := range entries {
		entry := ProcessEntry{PID: e.ProcessID, ParentPID: e.ParentProcessID}
		if e.ProcessID != 0 {
			entry.CommandLine = commandLineOf(e.ProcessID)
			if h, err := syscall.OpenProcess(ProcessQueryLimitedInformation, false, e.ProcessID); err == nil {
				if counters, err := memoryCounters(h); err == nil {
					entry.WorkingSetBytes = SomeU64(uint64(counters.WorkingSetSize))
				}
				if created, err := CreationTicks(h); err == nil {
					entry.Created = created
				}
				_ = syscall.CloseHandle(h)
			}
		}
		table = append(table, entry)
	}
	return table, nil
}

func platformProcessUsageOf(pid uint32) (ProcessUsage, error) {
	h, err := syscall.OpenProcess(ProcessQueryLimitedInformation, false, pid)
	if err != nil {
		return ProcessUsage{}, fmt.Errorf("OpenProcess %d: %w", pid, err)
	}
	defer syscall.CloseHandle(h)
	counters, err := memoryCounters(h)
	if err != nil {
		return ProcessUsage{}, err
	}
	return ProcessUsage{
		ResidentBytes:  uint64(counters.WorkingSetSize),
		FootprintBytes: uint64(counters.PrivateUsage),
	}, nil
}
