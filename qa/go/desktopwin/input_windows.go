//go:build windows

package desktopwin

import (
	"fmt"
	"time"
	"unsafe"
)

// The virtual-key codes journeys use.
const (
	VKControl  uint16 = 0x11
	VKLWin     uint16 = 0x5B
	VKRControl uint16 = 0xA3
)

const (
	inputKeyboard = 1
	keyExtended   = 0x0001
	keyUp         = 0x0002
	mapvkVkToVsc  = 0
)

// keyboardInput is INPUT holding a KEYBDINPUT, padded to the size of the MOUSEINPUT member
// (40 bytes on 64-bit Windows); SendInput rejects any other size.
type keyboardInput struct {
	kind  uint32
	_     uint32
	vk    uint16
	scan  uint16
	flags uint32
	time  uint32
	extra uintptr
	_     [8]byte
}

func isExtendedVK(vk uint16) bool {
	switch {
	case vk >= 0x21 && vk <= 0x28, vk >= 0x2C && vk <= 0x2E, vk >= 0x5B && vk <= 0x5D:
		return true
	}
	return vk == 0x6F || vk == 0x90 || vk == 0xA3 || vk == 0xA5
}

func keyEvent(vk uint16, up bool) keyboardInput {
	var flags uint32
	if up {
		flags |= keyUp
	}
	if isExtendedVK(vk) {
		flags |= keyExtended
	}
	// SendInput does not derive the scan code from the virtual key.
	scan, _, _ := procMapVirtualKeyW.Call(uintptr(vk), mapvkVkToVsc)
	return keyboardInput{kind: inputKeyboard, vk: vk, scan: uint16(scan), flags: flags}
}

func sendBatch(inputs []keyboardInput) error {
	if len(inputs) == 0 {
		return nil
	}
	n, _, err := procSendInput.Call(uintptr(len(inputs)), uintptr(unsafe.Pointer(&inputs[0])), unsafe.Sizeof(inputs[0]))
	if int(uint32(n)) != len(inputs) {
		return fmt.Errorf("SendInput inserted %d of %d (blocked by UIPI or a secure desktop?): %v", uint32(n), len(inputs), err)
	}
	return nil
}

// PressChord presses keys in order, holds, and releases them in reverse order.
func PressChord(keys []uint16, holdMs uint64) error {
	downs := make([]keyboardInput, 0, len(keys))
	ups := make([]keyboardInput, 0, len(keys))
	for _, key := range keys {
		downs = append(downs, keyEvent(key, false))
	}
	for i := len(keys) - 1; i >= 0; i-- {
		ups = append(ups, keyEvent(keys[i], true))
	}
	if err := sendBatch(downs); err != nil {
		return err
	}
	pause(holdMs)
	return sendBatch(ups)
}

// HoldKey holds key for holdMs and returns the moment just before its release. name is the key's
// name in errors.
func HoldKey(key uint16, name string, holdMs uint64) (time.Time, error) {
	if err := sendBatch([]keyboardInput{keyEvent(key, false)}); err != nil {
		return time.Time{}, fmt.Errorf("press %s: %w", name, err)
	}
	pause(holdMs)
	released := time.Now()
	if err := sendBatch([]keyboardInput{keyEvent(key, true)}); err != nil {
		return time.Time{}, fmt.Errorf("release %s: %w", name, err)
	}
	return released, nil
}
