//go:build windows

package desktopwin

import (
	"fmt"
	"strings"
	"sync"
	"syscall"
	"time"
	"unsafe"

	"github.com/bogusyogi/rightkit/qa/go/overlayqa"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

var (
	user32                       = syscall.NewLazyDLL("user32.dll")
	procEnumWindows              = user32.NewProc("EnumWindows")
	procGetWindowRect            = user32.NewProc("GetWindowRect")
	procGetWindowTextW           = user32.NewProc("GetWindowTextW")
	procGetWindowThreadProcessID = user32.NewProc("GetWindowThreadProcessId")
	procIsWindowVisible          = user32.NewProc("IsWindowVisible")
	procSetCursorPos             = user32.NewProc("SetCursorPos")
	procWindowFromPoint          = user32.NewProc("WindowFromPoint")
	procGetForegroundWindow      = user32.NewProc("GetForegroundWindow")
	procMouseEvent               = user32.NewProc("mouse_event")
	procSendInput                = user32.NewProc("SendInput")
	procMapVirtualKeyW           = user32.NewProc("MapVirtualKeyW")
)

const (
	mouseLeftDown = 0x0002
	mouseLeftUp   = 0x0004
)

// TopWindow is one top-level window of the process under test.
type TopWindow struct {
	Hwnd       string
	Title      string
	Visible    bool
	X, Y, W, H int
}

// PointTarget is the window under a screen point.
type PointTarget struct {
	Hwnd       string
	Pid        uint32
	OwnProcess bool
	Title      string
}

func hwndText(hwnd uintptr) string { return fmt.Sprintf("0x%X", hwnd) }

func titleOf(hwnd uintptr) string {
	var buffer [256]uint16
	count, _, _ := procGetWindowTextW.Call(hwnd, uintptr(unsafe.Pointer(&buffer[0])), uintptr(len(buffer)))
	if int32(count) <= 0 {
		return ""
	}
	return syscall.UTF16ToString(buffer[:int32(count)])
}

func ownerPid(hwnd uintptr) uint32 {
	var pid uint32
	procGetWindowThreadProcessID.Call(hwnd, uintptr(unsafe.Pointer(&pid)))
	return pid
}

var (
	enumMu    sync.Mutex
	enumPid   uint32
	enumFound []TopWindow
	enumErr   error
	// One callback for the process: syscall.NewCallback slots are never freed.
	enumCallback = syscall.NewCallback(func(hwnd, _ uintptr) uintptr {
		if ownerPid(hwnd) != enumPid {
			return 1
		}
		var rect struct{ left, top, right, bottom int32 }
		if ok, _, err := procGetWindowRect.Call(hwnd, uintptr(unsafe.Pointer(&rect))); ok == 0 {
			// The callback has no error result; TopWindows returns it.
			enumErr = fmt.Errorf("GetWindowRect %s: %w", hwndText(hwnd), err)
		}
		visible, _, _ := procIsWindowVisible.Call(hwnd)
		enumFound = append(enumFound, TopWindow{
			Hwnd:    hwndText(hwnd),
			Title:   titleOf(hwnd),
			Visible: int32(visible) != 0,
			X:       int(rect.left),
			Y:       int(rect.top),
			W:       int(rect.right - rect.left),
			H:       int(rect.bottom - rect.top),
		})
		return 1
	})
)

// TopWindows is every top-level window of process pid, visible or not, tool windows included.
// A failed listing is an error: an empty list would pass AssertNoAuxBlockers.
func TopWindows(pid uint32) ([]TopWindow, error) {
	enumMu.Lock()
	defer enumMu.Unlock()
	enumPid, enumFound, enumErr = pid, []TopWindow{}, nil
	if ok, _, err := procEnumWindows.Call(enumCallback, 0); ok == 0 {
		return nil, fmt.Errorf("EnumWindows: %w", err)
	}
	if enumErr != nil {
		return nil, enumErr
	}
	return enumFound, nil
}

// WindowAt is the window at screen point (x, y) and whether it belongs to process pid.
func WindowAt(x, y int, pid uint32) PointTarget {
	// POINT is passed by value: both int32 halves in one 64-bit argument.
	point := uintptr(uint64(uint32(int32(x))) | uint64(uint32(int32(y)))<<32)
	hwnd, _, _ := procWindowFromPoint.Call(point)
	var under uint32
	title := ""
	if hwnd != 0 {
		under = ownerPid(hwnd)
		title = titleOf(hwnd)
	}
	return PointTarget{Hwnd: hwndText(hwnd), Pid: under, OwnProcess: under == pid, Title: title}
}

func pause(ms uint64) { time.Sleep(time.Duration(ms) * time.Millisecond) }

// A pointer that did not move would leave a hover or click check looking at the wrong place.
func setCursor(x, y int) error {
	if ok, _, err := procSetCursorPos.Call(uintptr(int32(x)), uintptr(int32(y))); ok == 0 {
		return fmt.Errorf("SetCursorPos(%d, %d): %w", x, y, err)
	}
	return nil
}

// MoveTo moves the real cursor and lets hover handling see it.
func MoveTo(x, y int) error {
	if err := setCursor(x, y); err != nil {
		return err
	}
	pause(220)
	return nil
}

// ClickAt moves to (x, y) and presses and releases the left button there.
func ClickAt(x, y int) error {
	if err := setCursor(x, y); err != nil {
		return err
	}
	pause(80)
	procMouseEvent.Call(mouseLeftDown, 0, 0, 0, 0)
	pause(70)
	procMouseEvent.Call(mouseLeftUp, 0, 0, 0, 0)
	pause(180)
	return nil
}

// WindowJSON is {hwnd, title, visible, x, y, w, h}.
func WindowJSON(window TopWindow) map[string]any {
	return map[string]any{
		"hwnd": window.Hwnd, "title": window.Title, "visible": window.Visible,
		"x": window.X, "y": window.Y, "w": window.W, "h": window.H,
	}
}

// TargetJSON is {hwnd, pid, own_process, title}.
func TargetJSON(target PointTarget) map[string]any {
	return map[string]any{"hwnd": target.Hwnd, "pid": target.Pid, "own_process": target.OwnProcess, "title": target.Title}
}

// AssertNoAuxBlockers records, and fails the test unless, no visible top-level window of pid has a title
// containing one of titles. label names the check (no_aux_blockers_<label>).
func AssertNoAuxBlockers(t owner.TB, report *overlayqa.StepReport, pid uint32, titles []string, label string) {
	t.Helper()
	windows, err := TopWindows(pid)
	if err != nil {
		t.Fatalf("%v", err)
	}
	blockers := []map[string]any{}
	for _, w := range windows {
		if !w.Visible {
			continue
		}
		for _, title := range titles {
			if strings.Contains(w.Title, title) {
				blockers = append(blockers, WindowJSON(w))
				break
			}
		}
	}
	name := "no_aux_blockers_" + label
	report.Add(name, len(blockers) == 0, map[string]any{"windows": blockers})
	if len(blockers) != 0 {
		t.Fatalf("%s: %v", name, blockers)
	}
}
