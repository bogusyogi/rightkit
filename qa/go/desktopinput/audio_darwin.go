//go:build darwin && !ios && (amd64 || arm64)

package desktopinput

import (
	"context"
	"errors"
	"fmt"
	"math"
	"os/exec"
	"time"
	"unsafe"
)

const (
	audioSystem        = 1
	selectorOutput     = 0x644F7574 // 'dOut'
	selectorVolume     = 0x766F6C6D // 'volm'
	selectorMute       = 0x6D757465 // 'mute'
	scopeGlobal        = 0x676C6F62 // 'glob'
	scopeOutput        = 0x6F757470 // 'outp'
	playOverrun        = 10 * time.Second
	volumeSetTolerance = 0.07 // devices step their volume
)

type audioAddress struct{ selector, scope, element uint32 }

func hasProperty(object uint32, address *audioAddress) bool {
	return call(addr_AudioObjectHasProperty, uintptr(object), uintptr(unsafe.Pointer(address)))&0xff != 0
}

func getProperty(object uint32, address audioAddress, value unsafe.Pointer) error {
	size := uint32(4)
	status := int32(call(addr_AudioObjectGetPropertyData, uintptr(object), uintptr(unsafe.Pointer(&address)), 0, 0,
		uintptr(unsafe.Pointer(&size)), uintptr(value)))
	if status != 0 {
		return fmt.Errorf("desktopinput: read the speakers: OSStatus %d", status)
	}
	return nil
}

func setProperty(object uint32, address audioAddress, value unsafe.Pointer) error {
	status := int32(call(addr_AudioObjectSetPropertyData, uintptr(object), uintptr(unsafe.Pointer(&address)), 0, 0,
		4, uintptr(value)))
	if status != 0 {
		return fmt.Errorf("desktopinput: set the speakers: OSStatus %d", status)
	}
	return nil
}

// loudSpeakers sets the default output to level, unmuted, and returns what puts it back.
func loudSpeakers(level float32) (restore func() error, err error) {
	var device uint32
	if err := getProperty(audioSystem, audioAddress{selectorOutput, scopeGlobal, 0}, unsafe.Pointer(&device)); err != nil {
		return nil, err
	}
	var undo []func() error
	restore = func() (failed error) {
		for _, back := range undo {
			failed = errors.Join(failed, back())
		}
		return failed
	}
	volumes := 0
	// The main element where the device has one, else its left and right channels.
	for _, element := range []uint32{0, 1, 2} {
		address := audioAddress{selectorVolume, scopeOutput, element}
		if !hasProperty(device, &address) {
			continue
		}
		previous := new(float32)
		if err := getProperty(device, address, unsafe.Pointer(previous)); err != nil {
			return nil, errors.Join(err, restore())
		}
		undo = append(undo, func() error { return setProperty(device, address, unsafe.Pointer(previous)) })
		want, set := level, float32(0)
		if err := errors.Join(setProperty(device, address, unsafe.Pointer(&want)), getProperty(device, address, unsafe.Pointer(&set))); err != nil {
			return nil, errors.Join(err, restore())
		}
		if math.Abs(float64(set-level)) > volumeSetTolerance {
			return nil, errors.Join(fmt.Errorf("desktopinput: the speakers are at %.2f after asking for %.2f", set, level), restore())
		}
		volumes++
		if element == 0 {
			break
		}
	}
	if volumes == 0 {
		return nil, errors.New("desktopinput: the default output has no volume that can be set")
	}
	mute := audioAddress{selectorMute, scopeOutput, 0}
	if hasProperty(device, &mute) {
		previous, off := new(uint32), new(uint32)
		if err := getProperty(device, mute, unsafe.Pointer(previous)); err != nil {
			return nil, errors.Join(err, restore())
		}
		undo = append(undo, func() error { return setProperty(device, mute, unsafe.Pointer(previous)) })
		if err := setProperty(device, mute, unsafe.Pointer(off)); err != nil {
			return nil, errors.Join(err, restore())
		}
	}
	return restore, nil
}

func playSpeakers(ctx context.Context, path string, level float32, length time.Duration) (err error) {
	restore, err := undoable(func() (func() error, error) { return loudSpeakers(level) })
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, restore()) }()
	bounded, cancel := context.WithTimeout(ctx, length+playOverrun)
	defer cancel()
	if err := exec.CommandContext(bounded, "/usr/bin/afplay", path).Run(); err != nil {
		if ctx.Err() != nil {
			return context.Cause(ctx)
		}
		return fmt.Errorf("desktopinput: afplay %s: %w", path, err)
	}
	return nil
}
