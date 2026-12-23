//go:build windows && (amd64 || arm64)

package desktopinput

import (
	"context"
	"errors"
	"fmt"
	"os/exec"
	"path/filepath"
	"strconv"
	"syscall"
	"time"
	"unsafe"
)

var (
	user32   = syscall.NewLazyDLL("user32.dll")
	kernel32 = syscall.NewLazyDLL("kernel32.dll")

	procSendInput                = user32.NewProc("SendInput")
	procMapVirtualKeyW           = user32.NewProc("MapVirtualKeyW")
	procGetForegroundWindow      = user32.NewProc("GetForegroundWindow")
	procSetForegroundWindow      = user32.NewProc("SetForegroundWindow")
	procGetWindowThreadProcessID = user32.NewProc("GetWindowThreadProcessId")
	procGetClassNameW            = user32.NewProc("GetClassNameW")
	procFindWindowW              = user32.NewProc("FindWindowW")
	procGetShellWindow           = user32.NewProc("GetShellWindow")
	procIsWindow                 = user32.NewProc("IsWindow")
	procSetCursorPos             = user32.NewProc("SetCursorPos")
	procGetLastInputInfo         = user32.NewProc("GetLastInputInfo")
	procGetTickCount             = kernel32.NewProc("GetTickCount")
	procOpenProcess              = kernel32.NewProc("OpenProcess")
	procQueryFullProcessImage    = kernel32.NewProc("QueryFullProcessImageNameW")
)

const (
	inputMouse            = 0
	inputKeyboard         = 1
	keyExtended           = 0x0001
	keyUp                 = 0x0002
	mouseMove             = 0x0001
	processQueryLimited   = 0x1000
	desktopWait           = 4 * time.Second
	restoreWait           = 2 * time.Second
	foregroundPollWindows = 50 * time.Millisecond
)

// keyboardInput and mouseInput are INPUT on 64-bit Windows: the type, four bytes of padding and the
// 32-byte union.
type keyboardInput struct {
	kind  uint32
	_     uint32
	vk    uint16
	scan  uint16
	flags uint32
	time  uint32
	_     uint32
	extra uintptr
	_     [8]byte
}

type mouseInput struct {
	kind      uint32
	_         uint32
	dx, dy    int32
	mouseData uint32
	flags     uint32
	time      uint32
	_         uint32
	extra     uintptr
}

var (
	_ [40]byte = [unsafe.Sizeof(keyboardInput{})]byte{}
	_ [40]byte = [unsafe.Sizeof(mouseInput{})]byte{}
)

// detach keeps a tree or console interrupt of the parent from taking the target process with it.
func detach(cmd *exec.Cmd) {
	const newProcessGroup, noConsoleWindow = 0x00000200, 0x08000000
	cmd.SysProcAttr = &syscall.SysProcAttr{CreationFlags: newProcessGroup | noConsoleWindow}
}

// shieldTarget: a write to a closed pipe is an ordinary error here.
func shieldTarget() {}

func virtualKey(key Key) (vk uint16, flags uint32, err error) {
	switch {
	case key >= KeyA && key <= KeyZ:
		return 0x41 + uint16(key-KeyA), 0, nil
	case key >= Key0 && key <= Key9:
		return 0x30 + uint16(key-Key0), 0, nil
	case key >= KeyF1 && key <= KeyF24:
		return 0x70 + uint16(key-KeyF1), 0, nil
	}
	switch key {
	case KeyRightControl:
		return 0xA3, keyExtended, nil
	case KeyLeftControl:
		return 0xA2, 0, nil
	case KeyShift:
		return 0xA0, 0, nil
	case KeyAlt:
		return 0xA4, 0, nil
	case KeySpace:
		return 0x20, 0, nil
	case KeyEscape:
		return 0x1B, 0, nil
	case KeyEnter:
		return 0x0D, 0, nil
	case KeyCommand:
		return 0x5B, keyExtended, nil
	}
	return 0, 0, fmt.Errorf("desktopinput: key %d does not exist on Windows", key)
}

func sendInput(first unsafe.Pointer, count int) error {
	sent, _, callErr := procSendInput.Call(uintptr(count), uintptr(first), unsafe.Sizeof(keyboardInput{}))
	if int(sent) != count {
		return fmt.Errorf("SendInput took %d of %d events: %v", sent, count, callErr)
	}
	return nil
}

func keyEvents(keys []Key) (press, release func() error, err error) {
	downs := make([]keyboardInput, len(keys))
	ups := make([]keyboardInput, len(keys))
	for i, key := range keys {
		vk, flags, err := virtualKey(key)
		if err != nil {
			return nil, nil, err
		}
		scan, _, _ := procMapVirtualKeyW.Call(uintptr(vk), 0)
		downs[i] = keyboardInput{kind: inputKeyboard, vk: vk, scan: uint16(scan), flags: flags}
		ups[len(keys)-1-i] = keyboardInput{kind: inputKeyboard, vk: vk, scan: uint16(scan), flags: flags | keyUp}
	}
	press = func() error { return sendInput(unsafe.Pointer(&downs[0]), len(downs)) }
	release = func() error {
		if sendInput(unsafe.Pointer(&ups[0]), len(ups)) == nil {
			return nil
		}
		var failed error
		for i := range ups {
			failed = errors.Join(failed, sendInput(unsafe.Pointer(&ups[i]), 1))
		}
		return failed
	}
	return press, release, nil
}

// ownInput is a pointer move by nothing. Windows lets a process take the foreground when it made
// the last input; no key reaches the program in front.
func ownInput() error {
	move := mouseInput{kind: inputMouse, flags: mouseMove}
	return sendInput(unsafe.Pointer(&move), 1)
}

func foreground() uintptr {
	h, _, _ := procGetForegroundWindow.Call()
	return h
}

func windowOwner(window uintptr) (thread, pid uint32) {
	tid, _, _ := procGetWindowThreadProcessID.Call(window, uintptr(unsafe.Pointer(&pid)))
	return uint32(tid), pid
}

func programOf(window uintptr) string {
	if window == 0 {
		return "no window"
	}
	_, pid := windowOwner(window)
	process, _, _ := procOpenProcess.Call(processQueryLimited, 0, uintptr(pid))
	if process != 0 {
		defer syscall.CloseHandle(syscall.Handle(process))
		buf := make([]uint16, 1024)
		n := uint32(len(buf))
		if ok, _, _ := procQueryFullProcessImage.Call(process, 0, uintptr(unsafe.Pointer(&buf[0])), uintptr(unsafe.Pointer(&n))); ok != 0 {
			return filepath.Base(syscall.UTF16ToString(buf[:n]))
		}
	}
	return "process " + strconv.FormatUint(uint64(pid), 10)
}

func frontProgram(p *PasteTarget) (string, bool) {
	front := foreground()
	return programOf(front), front != 0 && front == uintptr(p.window)
}

func quickFocus(p *PasteTarget) bool {
	front := foreground()
	return front != 0 && front == uintptr(p.window)
}

type desktop struct{ earlier uintptr }

// requireFocus accepts the shell's own desktop window only, not a folder window of the same program.
func (*desktop) requireFocus() error {
	front := foreground()
	shell, _, _ := procGetShellWindow.Call()
	if front != 0 && shell != 0 {
		class := make([]uint16, 64)
		procGetClassNameW.Call(front, uintptr(unsafe.Pointer(&class[0])), uintptr(len(class)))
		name := syscall.UTF16ToString(class)
		_, frontPid := windowOwner(front)
		_, shellPid := windowOwner(shell)
		if frontPid == shellPid && (name == "Progman" || name == "WorkerW") {
			return nil
		}
	}
	return fmt.Errorf("%w: the desktop is not focused; in front: %s", ErrFocusLost, programOf(front))
}

func takeDesktop(ctx context.Context) (*desktop, error) {
	d := &desktop{earlier: foreground()}
	class, err := syscall.UTF16PtrFromString("Progman")
	if err != nil {
		return nil, err
	}
	window, _, _ := procFindWindowW.Call(uintptr(unsafe.Pointer(class)), 0)
	if window == 0 {
		return nil, errors.New("desktopinput: there is no desktop window")
	}
	deadline := time.Now().Add(desktopWait)
	for {
		if err := ownInput(); err != nil {
			return nil, err
		}
		procSetForegroundWindow.Call(window)
		time.Sleep(foregroundPollWindows)
		err := d.requireFocus()
		if err == nil {
			return d, nil
		}
		if ctx.Err() != nil || time.Now().After(deadline) {
			return nil, errors.Join(err, context.Cause(ctx), d.restore())
		}
	}
}

func (d *desktop) restore() error {
	if d.earlier == 0 {
		return nil
	}
	if alive, _, _ := procIsWindow.Call(d.earlier); alive == 0 {
		return errors.New("desktopinput: the earlier front window is gone")
	}
	deadline := time.Now().Add(restoreWait)
	for foreground() != d.earlier {
		if time.Now().After(deadline) {
			return errors.New("desktopinput: the earlier front window did not come back")
		}
		if err := ownInput(); err != nil {
			return err
		}
		procSetForegroundWindow.Call(d.earlier)
		time.Sleep(foregroundPollWindows)
	}
	return nil
}

func parkPointer(x, y int) error {
	if ok, _, err := procSetCursorPos.Call(uintptr(int32(x)), uintptr(int32(y))); ok == 0 {
		return fmt.Errorf("desktopinput: move the pointer: %w", err)
	}
	return nil
}

func userIdle() (time.Duration, error) {
	info := struct{ size, at uint32 }{size: 8}
	if ok, _, err := procGetLastInputInfo.Call(uintptr(unsafe.Pointer(&info))); ok == 0 {
		return 0, fmt.Errorf("desktopinput: the last input time cannot be read: %w", err)
	}
	now, _, _ := procGetTickCount.Call()
	// Both are 32-bit millisecond counts; the difference stays right across their wrap.
	return time.Duration(uint32(now)-info.at) * time.Millisecond, nil
}
