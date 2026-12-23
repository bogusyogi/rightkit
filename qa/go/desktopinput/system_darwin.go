//go:build darwin && !ios && (amd64 || arm64)

package desktopinput

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"os/signal"
	"regexp"
	"runtime"
	"strconv"
	"strings"
	"syscall"
	"time"
	"unsafe"

	"github.com/bogusyogi/rightkit/qa/go/desktopcapture"
)

const (
	toolTimeout      = 10 * time.Second
	encodingUTF8     = 0x08000100
	numberSInt64     = 4
	windowsOnScreen  = 1 | 16 // on screen only, without desktop elements
	eventMouseMoved  = 5
	desktopWait      = 4 * time.Second
	desktopPoll      = 100 * time.Millisecond
	flagShift        = 0x00020000
	flagControl      = 0x00040000
	flagAlternate    = 0x00080000
	flagCommand      = 0x00100000
	flagSecondaryFn  = 0x00800000
	deviceLeftCtrl   = 0x00000001
	deviceLeftShift  = 0x00000002
	deviceLeftCmd    = 0x00000008
	deviceLeftAlt    = 0x00000020
	deviceRightCtrl  = 0x00002000
	noAccessibility  = "desktopinput: this process has no Accessibility permission; key events would be dropped without an error"
	noScreenAccess   = "desktopinput: this process has no Screen Recording permission; pictures would show no windows"
	desktopOwnerName = "Finder"
)

func tool(ctx context.Context, path string, args ...string) (string, error) {
	ctx, cancel := context.WithTimeout(ctx, toolTimeout)
	defer cancel()
	out, err := exec.CommandContext(ctx, path, args...).Output()
	if err != nil {
		return "", fmt.Errorf("desktopinput: %s: %w", path, errors.Join(err, context.Cause(ctx)))
	}
	return string(out), nil
}

// detach keeps a signal to the parent's process group from taking the target process with it.
func detach(cmd *exec.Cmd) { cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true} }

// shieldTarget: a write to a dead parent's pipe must fail, not end the process before it released.
func shieldTarget() { signal.Ignore(syscall.SIGPIPE) }

var macKeys = map[Key]uint16{
	KeyRightControl: 62, KeyLeftControl: 59, KeyShift: 56, KeyAlt: 58, KeyCommand: 55, KeyFn: 63,
	KeySpace: 49, KeyEscape: 53, KeyEnter: 36,
	KeyF1: 122, KeyF2: 120, KeyF3: 99, KeyF4: 118, KeyF5: 96, KeyF6: 97, KeyF7: 98, KeyF8: 100, KeyF9: 101, KeyF10: 109,
	KeyF11: 103, KeyF12: 111, KeyF13: 105, KeyF14: 107, KeyF15: 113, KeyF16: 106, KeyF17: 64, KeyF18: 79, KeyF19: 80, KeyF20: 90,
	KeyA: 0, KeyB: 11, KeyC: 8, KeyD: 2, KeyE: 14, KeyF: 3, KeyG: 5, KeyH: 4, KeyI: 34, KeyJ: 38, KeyK: 40, KeyL: 37, KeyM: 46,
	KeyN: 45, KeyO: 31, KeyP: 35, KeyQ: 12, KeyR: 15, KeyS: 1, KeyT: 17, KeyU: 32, KeyV: 9, KeyW: 13, KeyX: 7, KeyY: 16, KeyZ: 6,
	Key0: 29, Key1: 18, Key2: 19, Key3: 20, Key4: 21, Key5: 23, Key6: 22, Key7: 26, Key8: 28, Key9: 25,
}

var macFlags = map[Key]uint64{
	KeyRightControl: flagControl | deviceRightCtrl,
	KeyLeftControl:  flagControl | deviceLeftCtrl,
	KeyShift:        flagShift | deviceLeftShift,
	KeyAlt:          flagAlternate | deviceLeftAlt,
	KeyCommand:      flagCommand | deviceLeftCmd,
	KeyFn:           flagSecondaryFn,
}

type macEvent struct {
	code  uint16
	down  bool
	flags uint64
}

func post(e macEvent) error {
	var down uintptr
	if e.down {
		down = 1
	}
	event := call(addr_CGEventCreateKeyboardEvent, 0, uintptr(e.code), down)
	if event == 0 {
		return fmt.Errorf("no event for key code %d", e.code)
	}
	defer call(addr_CFRelease, event)
	call(addr_CGEventSetFlags, event, uintptr(e.flags))
	call(addr_CGEventPost, 0, event) // the HID event tap
	return nil
}

func keyEvents(keys []Key) (press, release func() error, err error) {
	if call(addr_AXIsProcessTrusted)&0xff == 0 {
		return nil, nil, errors.New(noAccessibility)
	}
	var downs, ups []macEvent
	var held uint64
	for _, key := range keys {
		code, ok := macKeys[key]
		if !ok {
			return nil, nil, fmt.Errorf("desktopinput: key %d does not exist on macOS", key)
		}
		held |= macFlags[key]
		downs = append(downs, macEvent{code, true, held})
	}
	for i := len(keys) - 1; i >= 0; i-- {
		held = 0
		for _, key := range keys[:i] {
			held |= macFlags[key]
		}
		ups = append(ups, macEvent{macKeys[keys[i]], false, held})
	}
	send := func(events []macEvent) (failed error) {
		for _, e := range events {
			failed = errors.Join(failed, post(e))
		}
		return failed
	}
	return func() error { return send(downs) }, func() error { return send(ups) }, nil
}

var pidLine = regexp.MustCompile(`"?pid"?\s*=\s*"?(\d+)`)
var nameLine = regexp.MustCompile(`"(?:LSDisplayName|name)"\s*=\s*"([^"]*)"`)

// frontApp is the frontmost application as Launch Services names it.
func frontApp() (pid int, name string, err error) {
	ctx := context.Background()
	asn, err := tool(ctx, "/usr/bin/lsappinfo", "front")
	if err != nil {
		return 0, "", err
	}
	info, err := tool(ctx, "/usr/bin/lsappinfo", "info", "-only", "pid", "-only", "name", strings.TrimSuffix(strings.TrimSpace(asn), ":"))
	if err != nil {
		return 0, "", err
	}
	found := pidLine.FindStringSubmatch(info)
	if found == nil {
		return 0, "", errors.New("desktopinput: the front application has no process id")
	}
	pid, err = strconv.Atoi(found[1])
	name = "process " + found[1]
	if named := nameLine.FindStringSubmatch(info); named != nil {
		name = named[1]
	}
	return pid, name, err
}

func frontProgram(p *PasteTarget) (string, bool) {
	pid, name, err := frontApp()
	if err != nil {
		return "unknown", false
	}
	return name, pid == p.cmd.Process.Pid
}

// quickFocus asks the window's own process: it knows whether it is active, key and typing into the box.
func quickFocus(p *PasteTarget) bool {
	answer, err := p.ask("focus")
	return err == nil && answer.Focused
}

func cfString(text string) uintptr {
	bytes := append([]byte(text), 0)
	s := call(addr_CFStringCreateWithCString, 0, uintptr(unsafe.Pointer(&bytes[0])), encodingUTF8)
	runtime.KeepAlive(bytes)
	return s
}

// hasWindow reports whether the process shows an ordinary window.
func hasWindow(pid int) (bool, error) {
	list := call(addr_CGWindowListCopyWindowInfo, windowsOnScreen, 0)
	if list == 0 {
		return false, errors.New("desktopinput: the window list cannot be read")
	}
	defer call(addr_CFRelease, list)
	ownerKey, layerKey := cfString("kCGWindowOwnerPID"), cfString("kCGWindowLayer")
	defer call(addr_CFRelease, ownerKey)
	defer call(addr_CFRelease, layerKey)
	number := func(dictionary, key uintptr) int64 {
		value := int64(-1)
		if held := call(addr_CFDictionaryGetValue, dictionary, key); held != 0 {
			call(addr_CFNumberGetValue, held, numberSInt64, uintptr(unsafe.Pointer(&value)))
		}
		return value
	}
	count := int(call(addr_CFArrayGetCount, list))
	for i := 0; i < count; i++ {
		window := call(addr_CFArrayGetValueAtIndex, list, uintptr(i))
		if number(window, ownerKey) == int64(pid) && number(window, layerKey) == 0 {
			return true, nil
		}
	}
	return false, nil
}

// bringFront makes a process frontmost through the Accessibility API.
func bringFront(pid int) error {
	if call(addr_AXIsProcessTrusted)&0xff == 0 {
		return errors.New(noAccessibility)
	}
	application := call(addr_AXUIElementCreateApplication, uintptr(pid))
	if application == 0 {
		return errors.New("desktopinput: no accessibility object for the application")
	}
	defer call(addr_CFRelease, application)
	attribute := cfString("AXFrontmost")
	defer call(addr_CFRelease, attribute)
	pool := call(addr_objc_autoreleasePoolPush)
	defer call(addr_objc_autoreleasePoolPop, pool)
	yes := send(class("NSNumber"), "numberWithBool:", 1)
	if code := int32(call(addr_AXUIElementSetAttributeValue, application, attribute, yes)); code != 0 {
		return fmt.Errorf("desktopinput: the application did not come to the front (AXError %d)", code)
	}
	return nil
}

type desktop struct{ earlier, finder int }

func (d *desktop) requireFocus() error {
	pid, name, err := frontApp()
	if err != nil {
		return errors.Join(ErrFocusLost, err)
	}
	if pid != d.finder {
		return fmt.Errorf("%w: the desktop is not focused; in front: %s", ErrFocusLost, name)
	}
	open, err := hasWindow(d.finder)
	if err != nil {
		return errors.Join(ErrFocusLost, err)
	}
	if open {
		return fmt.Errorf("%w: a %s window is open and could take input", ErrFocusLost, desktopOwnerName)
	}
	return nil
}

// takeDesktop makes the file manager frontmost. It is the desktop only while it shows no window; an
// open window is never closed or hidden, so it is an error.
func takeDesktop(ctx context.Context) (*desktop, error) {
	earlier, _, err := frontApp()
	if err != nil {
		return nil, err
	}
	found, err := tool(ctx, "/usr/bin/pgrep", "-x", "-U", strconv.Itoa(os.Getuid()), desktopOwnerName)
	if err != nil {
		return nil, err
	}
	finder, err := strconv.Atoi(strings.TrimSpace(found))
	if err != nil {
		return nil, fmt.Errorf("desktopinput: one %s process expected: %w", desktopOwnerName, err)
	}
	d := &desktop{earlier: earlier, finder: finder}
	if err := bringFront(finder); err != nil {
		return nil, err
	}
	deadline := time.Now().Add(desktopWait)
	for {
		err := d.requireFocus()
		if err == nil {
			return d, nil
		}
		if ctx.Err() != nil || time.Now().After(deadline) {
			return nil, errors.Join(err, context.Cause(ctx), d.restore())
		}
		time.Sleep(desktopPoll)
	}
}

func (d *desktop) restore() error {
	if err := bringFront(d.earlier); err != nil {
		return err
	}
	deadline := time.Now().Add(desktopWait)
	for {
		pid, _, err := frontApp()
		if err == nil && pid == d.earlier {
			return nil
		}
		if time.Now().After(deadline) {
			return errors.Join(errors.New("desktopinput: the earlier front application did not come back"), err)
		}
		time.Sleep(desktopPoll)
	}
}

func parkPointer(x, y int) error {
	if call(addr_AXIsProcessTrusted)&0xff == 0 {
		return errors.New(noAccessibility)
	}
	point := &[2]float64{float64(x), float64(y)}
	if code := int32(callFloats(addr_CGWarpMouseCursorPosition, uintptr(unsafe.Pointer(point)))); code != 0 {
		return fmt.Errorf("desktopinput: move the pointer: CGError %d", code)
	}
	// A warp alone raises no hover; the moved event does. Neither presses a button.
	event := callFloats(addr_CGEventCreateMouseEvent, uintptr(unsafe.Pointer(point)), 0, eventMouseMoved, 0)
	if event == 0 {
		return errors.New("desktopinput: no pointer event")
	}
	defer call(addr_CFRelease, event)
	call(addr_CGEventPost, 0, event)
	return nil
}

var idleLine = regexp.MustCompile(`"HIDIdleTime"\s*=\s*(\d+)`)

func userIdle() (time.Duration, error) {
	out, err := tool(context.Background(), "/usr/sbin/ioreg", "-c", "IOHIDSystem", "-d", "4")
	if err != nil {
		return 0, err
	}
	found := idleLine.FindStringSubmatch(out)
	if found == nil {
		return 0, errors.New("desktopinput: the idle time cannot be read")
	}
	nanos, err := strconv.ParseInt(found[1], 10, 64)
	return time.Duration(nanos), err
}

func openGrabber(region desktopcapture.Rect) (func(context.Context, string) error, func(), error) {
	if call(addr_CGPreflightScreenCaptureAccess)&0xff == 0 {
		return nil, nil, errors.New(noScreenAccess)
	}
	box := fmt.Sprintf("%g,%g,%g,%g", region.X, region.Y, region.W, region.H)
	grab := func(ctx context.Context, path string) error {
		if err := os.Remove(path); err != nil && !errors.Is(err, os.ErrNotExist) {
			return err
		}
		if _, err := tool(ctx, "/usr/sbin/screencapture", "-x", "-t", "png", "-R", box, path); err != nil {
			return err
		}
		return os.Chmod(path, 0o600)
	}
	return grab, func() {}, nil
}
