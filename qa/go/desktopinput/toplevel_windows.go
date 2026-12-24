//go:build windows && (amd64 || arm64)

package desktopinput

import (
	"fmt"
	"slices"
	"strings"
	"syscall"
	"testing"
	"unsafe"
)

var (
	procEnumWindows     = user32.NewProc("EnumWindows")
	procIsWindowVisible = user32.NewProc("IsWindowVisible")
	procGetWindowRect   = user32.NewProc("GetWindowRect")
	procWindowFromPoint = user32.NewProc("WindowFromPoint")
	procGetCursorPos    = user32.NewProc("GetCursorPos")
)

// TopWindow is one top-level window.
type TopWindow struct {
	Hwnd    string `json:"hwnd"`
	Title   string `json:"title"`
	Visible bool   `json:"visible"`
	X       int32  `json:"x"`
	Y       int32  `json:"y"`
	W       int32  `json:"w"`
	H       int32  `json:"h"`
}

func windowProcess(hwnd uintptr) uint32 {
	var pid uint32
	procGetWindowThreadProcessID.Call(hwnd, uintptr(unsafe.Pointer(&pid)))
	return pid
}

func windowCaption(hwnd uintptr) string {
	var buffer [256]uint16
	count, _, _ := procGetWindowTextW.Call(hwnd, uintptr(unsafe.Pointer(&buffer[0])), uintptr(len(buffer)))
	return syscall.UTF16ToString(buffer[:count])
}

// TopWindows lists the top-level windows of pids; finding none is an error.
func TopWindows(pids []uint32) ([]TopWindow, error) {
	var found []TopWindow
	callback := syscall.NewCallback(func(hwnd, _ uintptr) uintptr {
		if !slices.Contains(pids, windowProcess(hwnd)) {
			return 1
		}
		var rect struct{ Left, Top, Right, Bottom int32 }
		procGetWindowRect.Call(hwnd, uintptr(unsafe.Pointer(&rect)))
		visible, _, _ := procIsWindowVisible.Call(hwnd)
		found = append(found, TopWindow{
			Hwnd: fmt.Sprintf("0x%X", hwnd), Title: windowCaption(hwnd), Visible: visible != 0,
			X: rect.Left, Y: rect.Top, W: rect.Right - rect.Left, H: rect.Bottom - rect.Top,
		})
		return 1
	})
	if ok, _, err := procEnumWindows.Call(callback, 0); ok == 0 {
		return nil, fmt.Errorf("desktopinput: list the top-level windows: %w", err)
	}
	if len(found) == 0 {
		return nil, fmt.Errorf("desktopinput: no top-level window belongs to the processes %v", pids)
	}
	return found, nil
}

// WindowAt is the window a click at the screen point would reach, and whether one of pids owns it.
func WindowAt(x, y int, pids []uint32) map[string]any {
	hwnd, _, _ := procWindowFromPoint.Call(uintptr(uint32(int32(x))) | uintptr(uint32(int32(y)))<<32)
	var pid uint32
	title := ""
	if hwnd != 0 {
		pid = windowProcess(hwnd)
		title = windowCaption(hwnd)
	}
	return map[string]any{"hwnd": fmt.Sprintf("0x%X", hwnd), "pid": pid, "own_process": slices.Contains(pids, pid), "title": title}
}

// HoldPointer reads where the pointer is now; restore puts it back there.
func HoldPointer() (restore func() error, err error) {
	var point struct{ X, Y int32 }
	if ok, _, err := procGetCursorPos.Call(uintptr(unsafe.Pointer(&point))); ok == 0 {
		return nil, fmt.Errorf("desktopinput: read the pointer: %w", err)
	}
	return func() error { return ParkPointer(int(point.X), int(point.Y)) }, nil
}

// VisibleTitled is the visible windows whose title holds one of titles; empty, not nil, without any.
func VisibleTitled(windows []TopWindow, titles []string) []TopWindow {
	found := []TopWindow{}
	for _, window := range windows {
		if window.Visible && slices.ContainsFunc(titles, func(title string) bool { return strings.Contains(window.Title, title) }) {
			found = append(found, window)
		}
	}
	return found
}

// KeepPointer puts the pointer back where it is now when the test ends.
func KeepPointer(t testing.TB) {
	t.Helper()
	restore, err := HoldPointer()
	if err != nil {
		t.Fatalf("%v", err)
	}
	t.Cleanup(func() {
		if err := restore(); err != nil {
			t.Errorf("put the pointer back: %v", err)
		}
	})
}
