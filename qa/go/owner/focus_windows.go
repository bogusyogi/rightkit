//go:build windows

package owner

import (
	"runtime"
	"strconv"
	"sync"
	"syscall"
	"unsafe"
)

var (
	user32                       = syscall.NewLazyDLL("user32.dll")
	kernel32                     = syscall.NewLazyDLL("kernel32.dll")
	procGetForegroundWindow      = user32.NewProc("GetForegroundWindow")
	procGetWindowThreadProcessID = user32.NewProc("GetWindowThreadProcessId")
	procSetWinEventHook          = user32.NewProc("SetWinEventHook")
	procUnhookWinEvent           = user32.NewProc("UnhookWinEvent")
	procPeekMessageW             = user32.NewProc("PeekMessageW")
	procDispatchMessageW         = user32.NewProc("DispatchMessageW")
	procMsgWaitForMultipleObject = user32.NewProc("MsgWaitForMultipleObjects")
	procCreateEventW             = kernel32.NewProc("CreateEventW")
	procSetEvent                 = kernel32.NewProc("SetEvent")
	procGetCurrentThreadID       = kernel32.NewProc("GetCurrentThreadId")
)

const (
	eventSystemForeground = 0x0003
	winEventOutOfContext  = 0x0000
	pmNoRemove            = 0x0000
	pmRemove              = 0x0001
	qsAllInput            = 0x04FF
	infiniteWait          = 0xFFFFFFFF
	waitObject0           = 0
)

// winMsg is MSG.
type winMsg struct {
	hwnd     uintptr
	message  uint32
	wParam   uintptr
	lParam   uintptr
	time     uint32
	ptX      int32
	ptY      int32
	lPrivate uint32
}

// winObservers maps the OS thread that installed a hook to its observer: an out-of-context hook
// is called back on that thread while it dispatches messages (the Rust thread_local OBSERVER).
var winObservers sync.Map

var winEventCallback = syscall.NewCallback(func(hook, event, hwnd, idObject, idChild, thread, ms uintptr) uintptr {
	tid, _, _ := procGetCurrentThreadID.Call()
	if f, ok := winObservers.Load(uint32(tid)); ok {
		f.(func(uintptr))(hwnd)
	}
	return 0
})

// foregroundNow is the foreground window: whether there is one, its thread and process ids.
func foregroundNow() (present bool, threadID, pid uint32, hwnd uintptr) {
	h, _, _ := procGetForegroundWindow.Call()
	if h == 0 {
		return false, 0, 0, 0
	}
	tid, _, _ := procGetWindowThreadProcessID.Call(h, uintptr(unsafe.Pointer(&pid)))
	return true, uint32(tid), pid, h
}

// frontmostApp is focus_watch::frontmost on Windows: "<pid>:<hwnd hex>" of the foreground window,
// nil when it cannot be read.
func frontmostApp() *string {
	present, tid, pid, h := foregroundNow()
	if !present || tid == 0 || pid == 0 {
		return nil
	}
	s := strconv.FormatUint(uint64(pid), 10) + ":" + strconv.FormatUint(uint64(h), 16)
	return &s
}

// startMonitor is hook::Monitor::start: a thread with a message queue installs a foreground
// WinEvent hook, records the current foreground once, then every change, until stopped (when it
// records once more). It returns false when the hook cannot be installed; the caller counts that
// failure.
func startMonitor(w *foregroundWatch) (func(), bool) {
	ev, _, _ := procCreateEventW.Call(0, 1, 0, 0) // manual-reset, unsignalled
	if ev == 0 {
		return nil, false
	}
	record := func(hwnd uintptr) {
		var pid uint32
		var tid uintptr
		if hwnd != 0 {
			tid, _, _ = procGetWindowThreadProcessID.Call(hwnd, uintptr(unsafe.Pointer(&pid)))
		}
		w.recordWindows(hwnd != 0, uint32(tid), pid, hwnd)
	}
	ready := make(chan bool, 1)
	done := make(chan struct{})
	go func() {
		defer close(done)
		runtime.LockOSThread()
		defer runtime.UnlockOSThread()
		tidRaw, _, _ := procGetCurrentThreadID.Call()
		tid := uint32(tidRaw)
		winObservers.Store(tid, record)
		defer winObservers.Delete(tid)
		var msg winMsg
		procPeekMessageW.Call(uintptr(unsafe.Pointer(&msg)), 0, 0, 0, pmNoRemove)
		hook, _, _ := procSetWinEventHook.Call(eventSystemForeground, eventSystemForeground, 0,
			winEventCallback, 0, 0, winEventOutOfContext)
		if hook == 0 {
			ready <- false
			return
		}
		fg, _, _ := procGetForegroundWindow.Call()
		record(fg)
		ready <- true
		handle := ev
		for {
			wake, _, _ := procMsgWaitForMultipleObject.Call(1, uintptr(unsafe.Pointer(&handle)), 0, infiniteWait, qsAllInput)
			wake32 := uint32(wake)
			if wake32 != waitObject0 && wake32 != waitObject0+1 {
				w.noteFailure()
				break
			}
			for {
				got, _, _ := procPeekMessageW.Call(uintptr(unsafe.Pointer(&msg)), 0, 0, 0, pmRemove)
				if got == 0 {
					break
				}
				procDispatchMessageW.Call(uintptr(unsafe.Pointer(&msg)))
			}
			if wake32 == waitObject0 {
				break
			}
		}
		if ok, _, _ := procUnhookWinEvent.Call(hook); ok == 0 {
			w.noteFailure()
		}
		fg, _, _ = procGetForegroundWindow.Call()
		record(fg)
	}()
	if !<-ready {
		<-done
		_ = syscall.CloseHandle(syscall.Handle(ev))
		return nil, false
	}
	var once sync.Once
	return func() {
		once.Do(func() {
			procSetEvent.Call(ev)
			<-done
			_ = syscall.CloseHandle(syscall.Handle(ev))
		})
	}, true
}
