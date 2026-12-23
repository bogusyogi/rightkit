//go:build windows && (amd64 || arm64)

package desktopinput

import (
	"errors"
	"fmt"
	"runtime"
	"strings"
	"syscall"
	"time"
	"unsafe"
)

var (
	procRegisterClassExW     = user32.NewProc("RegisterClassExW")
	procCreateWindowExW      = user32.NewProc("CreateWindowExW")
	procDefWindowProcW       = user32.NewProc("DefWindowProcW")
	procPostQuitMessage      = user32.NewProc("PostQuitMessage")
	procPeekMessageW         = user32.NewProc("PeekMessageW")
	procTranslateMessage     = user32.NewProc("TranslateMessage")
	procDispatchMessageW     = user32.NewProc("DispatchMessageW")
	procShowWindow           = user32.NewProc("ShowWindow")
	procBringWindowToTop     = user32.NewProc("BringWindowToTop")
	procSetFocus             = user32.NewProc("SetFocus")
	procAttachThreadInput    = user32.NewProc("AttachThreadInput")
	procGetGUIThreadInfo     = user32.NewProc("GetGUIThreadInfo")
	procGetClientRect        = user32.NewProc("GetClientRect")
	procMoveWindow           = user32.NewProc("MoveWindow")
	procSendMessageW         = user32.NewProc("SendMessageW")
	procSetWindowTextW       = user32.NewProc("SetWindowTextW")
	procGetWindowTextW       = user32.NewProc("GetWindowTextW")
	procGetWindowTextLengthW = user32.NewProc("GetWindowTextLengthW")
	procGetModuleHandleW     = kernel32.NewProc("GetModuleHandleW")
	procGetCurrentThreadID   = kernel32.NewProc("GetCurrentThreadId")
)

const (
	wmDestroy      = 0x0002
	wmSize         = 0x0005
	wmSetFocus     = 0x0007
	wmQuit         = 0x0012
	emSetLimitText = 0x00C5
	wsOverlapped   = 0x00CF0000
	wsChildText    = 0x40000000 | 0x10000000 | 0x00200000 // WS_CHILD | WS_VISIBLE | WS_VSCROLL
	esText         = 0x0004 | 0x0040 | 0x1000             // ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN
	wsExTopmost    = 0x00000008
	swShow         = 5
	pmRemove       = 0x0001
)

type windowClass struct {
	size, style                        uint32
	proc                               uintptr
	classExtra, windowExtra            int32
	instance, icon, cursor, background uintptr
	menuName, className                *uint16
	smallIcon                          uintptr
}

type message struct {
	window         uintptr
	message        uint32
	wParam, lParam uintptr
	time           uint32
	x, y           int32
	private        uint32
}

type rect32 struct{ left, top, right, bottom int32 }

type guiThreadInfo struct {
	size, flags                                        uint32
	active, focus, capture, menuOwner, moveSize, caret uintptr
	caretArea                                          rect32
}

var (
	_ [72]byte = [unsafe.Sizeof(guiThreadInfo{})]byte{}
	_ [80]byte = [unsafe.Sizeof(windowClass{})]byte{}
)

func targetSupported() error { return nil }

// editWindow is the one text box of the target process.
var editWindow uintptr

func fillClient(window uintptr) {
	var area rect32
	procGetClientRect.Call(window, uintptr(unsafe.Pointer(&area)))
	procMoveWindow.Call(editWindow, 0, 0, uintptr(area.right), uintptr(area.bottom), 1)
}

func targetProc(window, msg, wParam, lParam uintptr) uintptr {
	switch uint32(msg) {
	case wmSetFocus:
		// Activation focuses the frame; the paste must land in the box.
		procSetFocus.Call(editWindow)
		return 0
	case wmSize:
		if editWindow != 0 {
			fillClient(window)
		}
	case wmDestroy:
		procPostQuitMessage.Call(0)
		return 0
	}
	result, _, _ := procDefWindowProcW.Call(window, msg, wParam, lParam)
	return result
}

// pump handles the waiting messages and reports false once the window is gone.
func pump() bool {
	var msg message
	for {
		got, _, _ := procPeekMessageW.Call(uintptr(unsafe.Pointer(&msg)), 0, 0, 0, pmRemove)
		if got == 0 {
			return true
		}
		if msg.message == wmQuit {
			return false
		}
		procTranslateMessage.Call(uintptr(unsafe.Pointer(&msg)))
		procDispatchMessageW.Call(uintptr(unsafe.Pointer(&msg)))
	}
}

func createTarget(title string) (uintptr, error) {
	className, err := syscall.UTF16PtrFromString("RightKitQaPasteTarget")
	if err != nil {
		return 0, err
	}
	caption, err := syscall.UTF16PtrFromString(title)
	if err != nil {
		return 0, err
	}
	editClass, err := syscall.UTF16PtrFromString("EDIT")
	if err != nil {
		return 0, err
	}
	instance, _, _ := procGetModuleHandleW.Call(0)
	class := windowClass{
		proc:       syscall.NewCallback(targetProc),
		instance:   instance,
		background: 6, // COLOR_WINDOW + 1
		className:  className,
	}
	class.size = uint32(unsafe.Sizeof(class))
	if atom, _, err := procRegisterClassExW.Call(uintptr(unsafe.Pointer(&class))); atom == 0 {
		return 0, fmt.Errorf("register the window class: %w", err)
	}
	window, _, callErr := procCreateWindowExW.Call(wsExTopmost, uintptr(unsafe.Pointer(className)),
		uintptr(unsafe.Pointer(caption)), wsOverlapped, 100, 100, 640, 220, 0, 0, instance, 0)
	if window == 0 {
		return 0, fmt.Errorf("create the window: %w", callErr)
	}
	editWindow, _, callErr = procCreateWindowExW.Call(0, uintptr(unsafe.Pointer(editClass)), 0,
		wsChildText|esText, 0, 0, 0, 0, window, 0, instance, 0)
	if editWindow == 0 {
		return 0, fmt.Errorf("create the text box: %w", callErr)
	}
	procSendMessageW.Call(editWindow, emSetLimitText, 0, 0)
	fillClient(window)
	procShowWindow.Call(window, swShow)
	return window, nil
}

func takeForeground(window uintptr) {
	mine, _, _ := procGetCurrentThreadID.Call()
	for i := 0; i < 20 && foreground() != window; i++ {
		// A refused move only means this attempt may fail; the parent checks the outcome.
		_ = ownInput()
		var theirs uint32
		if front := foreground(); front != 0 {
			theirs, _ = windowOwner(front)
		}
		attach := theirs != 0 && uintptr(theirs) != mine
		if attach {
			procAttachThreadInput.Call(mine, uintptr(theirs), 1)
		}
		procBringWindowToTop.Call(window)
		procSetForegroundWindow.Call(window)
		if attach {
			procAttachThreadInput.Call(mine, uintptr(theirs), 0)
		}
		pump()
		time.Sleep(150 * time.Millisecond)
	}
	procSetFocus.Call(editWindow)
	pump()
}

func editText() string {
	length, _, _ := procGetWindowTextLengthW.Call(editWindow)
	buf := make([]uint16, length+1)
	n, _, _ := procGetWindowTextW.Call(editWindow, uintptr(unsafe.Pointer(&buf[0])), uintptr(len(buf)))
	return strings.ReplaceAll(syscall.UTF16ToString(buf[:n]), "\r\n", "\n")
}

// runPasteWindow keeps the window and its message loop on one thread.
func runPasteWindow(title string, requests <-chan request, reply func(response)) error {
	runtime.LockOSThread()
	window, err := createTarget(title)
	if err != nil {
		reply(response{Error: err.Error()})
		return err
	}
	takeForeground(window)
	thread, _, _ := procGetCurrentThreadID.Call()
	focused := func() bool {
		info := guiThreadInfo{}
		info.size = uint32(unsafe.Sizeof(info))
		ok, _, _ := procGetGUIThreadInfo.Call(thread, uintptr(unsafe.Pointer(&info)))
		return ok != 0 && foreground() == window && info.focus == editWindow
	}
	reply(response{Window: uint64(window), Focused: focused()})
	for {
		if !pump() {
			return errors.New("the window was closed")
		}
		select {
		case next := <-requests:
			// Input that arrived before the request is handled before its answer.
			if !pump() {
				return errors.New("the window was closed")
			}
			switch next.Op {
			case "text":
				reply(response{Text: editText(), Focused: focused()})
			case "clear":
				empty := []uint16{0}
				if ok, _, _ := procSetWindowTextW.Call(editWindow, uintptr(unsafe.Pointer(&empty[0]))); ok == 0 {
					reply(response{Error: "the text box was not cleared"})
				} else {
					reply(response{Focused: focused()})
				}
			case "focus":
				reply(response{Focused: focused()})
			default:
				reply(response{Error: "unknown request"})
			}
		case <-time.After(5 * time.Millisecond):
		}
	}
}
