//go:build windows

package rightctl

import (
	"errors"
	"fmt"
	"path/filepath"
	"strings"
	"syscall"
	"time"
	"unsafe"
)

var (
	screenUser32            = syscall.NewLazyDLL("user32.dll")
	screenKernel32          = syscall.NewLazyDLL("kernel32.dll")
	screenDwm               = syscall.NewLazyDLL("dwmapi.dll")
	screenEnumWindows       = screenUser32.NewProc("EnumWindows")
	screenIsWindowVisible   = screenUser32.NewProc("IsWindowVisible")
	screenWindowProcess     = screenUser32.NewProc("GetWindowThreadProcessId")
	screenWindowRect        = screenUser32.NewProc("GetWindowRect")
	screenMonitorFromRect   = screenUser32.NewProc("MonitorFromRect")
	screenClassName         = screenUser32.NewProc("GetClassNameW")
	screenForeground        = screenUser32.NewProc("GetForegroundWindow")
	screenWindowAttribute   = screenDwm.NewProc("DwmGetWindowAttribute")
	screenFullProcessImage  = screenKernel32.NewProc("QueryFullProcessImageNameW")
	screenCollect           = syscall.NewCallback(collectWindow)
	errNoWindows            = errors.New("the windows cannot be listed")
	collectedForScreenWatch []uintptr
)

const (
	queryLimitedInformation = 0x1000
	windowIsCloaked         = 14
)

// Only the one goroutine of a watch lists windows, one list at a time; the list is process-wide because a callback is for good.
func collectWindow(window, _ uintptr) uintptr {
	collectedForScreenWatch = append(collectedForScreenWatch, window)
	return 1
}

func imageOf(pid uint32) string {
	process, err := syscall.OpenProcess(queryLimitedInformation, false, pid)
	if err != nil {
		return ""
	}
	defer syscall.CloseHandle(process)
	text := make([]uint16, 32768)
	size := uint32(len(text))
	if ok, _, _ := screenFullProcessImage.Call(uintptr(process), 0, uintptr(unsafe.Pointer(&text[0])), uintptr(unsafe.Pointer(&size))); ok == 0 {
		return ""
	}
	return syscall.UTF16ToString(text[:size])
}

// taoEventTarget is the window in which every app made with tao takes its own messages. Windows calls it visible, and nothing is
// ever drawn in it.
const taoEventTarget = "Tao Thread Event Target"

func classOf(window uintptr) string {
	text := make([]uint16, 256)
	count, _, _ := screenClassName.Call(window, uintptr(unsafe.Pointer(&text[0])), uintptr(len(text)))
	return syscall.UTF16ToString(text[:count])
}

// shownBox is the size of a window a person can see: visible, not cloaked, and on a monitor.
func shownBox(window uintptr) (width, height int32, shown bool) {
	if visible, _, _ := screenIsWindowVisible.Call(window); visible == 0 {
		return 0, 0, false
	}
	var box struct{ left, top, right, bottom int32 }
	if ok, _, _ := screenWindowRect.Call(window, uintptr(unsafe.Pointer(&box))); ok == 0 {
		return 0, 0, false
	}
	var cloaked uint32
	_, _, _ = screenWindowAttribute.Call(window, windowIsCloaked, uintptr(unsafe.Pointer(&cloaked)), unsafe.Sizeof(cloaked))
	width, height = box.right-box.left, box.bottom-box.top
	if cloaked != 0 || width <= 1 || height <= 1 || classOf(window) == taoEventTarget {
		return 0, 0, false
	}
	monitor, _, _ := screenMonitorFromRect.Call(uintptr(unsafe.Pointer(&box)), 0)
	return width, height, monitor != 0
}

var watchScreen screenWatch = func(folder string, ready func(), see func(sighting), stop <-chan struct{}) error {
	inside := strings.ToLower(filepath.Clean(folder)) + `\`
	ours := func(window uintptr) (int, bool) {
		var pid uint32
		_, _, _ = screenWindowProcess.Call(window, uintptr(unsafe.Pointer(&pid)))
		return int(pid), pid != 0 && strings.HasPrefix(strings.ToLower(imageOf(pid)), inside)
	}
	for {
		collectedForScreenWatch = collectedForScreenWatch[:0]
		if ok, _, _ := screenEnumWindows.Call(screenCollect, 0); ok == 0 {
			return errNoWindows
		}
		front, _, _ := screenForeground.Call()
		for _, window := range collectedForScreenWatch {
			width, height, shown := shownBox(window)
			if !shown && window != front {
				continue
			}
			if pid, is := ours(window); is {
				what := fmt.Sprintf("a window of %dx%d, class %q", width, height, classOf(window))
				if window == front {
					what = "in front"
				}
				see(sighting{pid, what})
			}
		}
		ready()
		select {
		case <-stop:
			return nil
		case <-time.After(75 * time.Millisecond):
		}
	}
}
