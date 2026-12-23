//go:build windows && (amd64 || arm64)

package desktopinput

import (
	"context"
	"errors"
	"fmt"
	"math"
	"runtime"
	"syscall"
	"time"
	"unsafe"
)

var (
	ole32                = syscall.NewLazyDLL("ole32.dll")
	winmm                = syscall.NewLazyDLL("winmm.dll")
	procCoInitializeEx   = ole32.NewProc("CoInitializeEx")
	procCoUninitialize   = ole32.NewProc("CoUninitialize")
	procCoCreateInstance = ole32.NewProc("CoCreateInstance")
	procPlaySoundW       = winmm.NewProc("PlaySoundW")
)

var (
	classDeviceEnumerator = syscall.GUID{Data1: 0xBCDE0395, Data2: 0xE52F, Data3: 0x467C, Data4: [8]byte{0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E}}
	idDeviceEnumerator    = syscall.GUID{Data1: 0xA95664D2, Data2: 0x9614, Data3: 0x4F35, Data4: [8]byte{0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6}}
	idEndpointVolume      = syscall.GUID{Data1: 0x5CDF2C82, Data2: 0x841E, Data3: 0x4546, Data4: [8]byte{0x97, 0x22, 0x0C, 0xF7, 0x40, 0x78, 0x22, 0x9A}}
)

// Method numbers in the COM tables, IUnknown first.
const (
	comRelease         = 2
	enumDefaultDevice  = 4
	deviceActivate     = 3
	volumeSetScalar    = 7
	volumeGetScalar    = 9
	volumeSetMute      = 14
	volumeGetMute      = 15
	classContextAll    = 23
	soundSync          = 0x0000
	soundNoDefault     = 0x0002
	soundFile          = 0x00020000
	playOverrun        = 10 * time.Second
	playEarly          = 500 * time.Millisecond
	multithreadedModel = 0
)

func method(object unsafe.Pointer, index int) uintptr {
	table := *(*unsafe.Pointer)(object)
	return *(*uintptr)(unsafe.Add(table, index*int(unsafe.Sizeof(uintptr(0)))))
}

func hresult(what string, result uintptr) error {
	if int32(result) < 0 {
		return fmt.Errorf("desktopinput: %s: HRESULT 0x%08X", what, uint32(result))
	}
	return nil
}

func release(object unsafe.Pointer) { syscall.SyscallN(method(object, comRelease), uintptr(object)) }

func endpointVolume() (unsafe.Pointer, error) {
	var enumerator, device, volume unsafe.Pointer
	result, _, _ := procCoCreateInstance.Call(uintptr(unsafe.Pointer(&classDeviceEnumerator)), 0, classContextAll,
		uintptr(unsafe.Pointer(&idDeviceEnumerator)), uintptr(unsafe.Pointer(&enumerator)))
	if err := hresult("open the audio devices", result); err != nil {
		return nil, err
	}
	defer release(enumerator)
	// eRender, eConsole: the default speakers.
	result, _, _ = syscall.SyscallN(method(enumerator, enumDefaultDevice), uintptr(enumerator), 0, 0, uintptr(unsafe.Pointer(&device)))
	if err := hresult("find the default speakers", result); err != nil {
		return nil, err
	}
	defer release(device)
	result, _, _ = syscall.SyscallN(method(device, deviceActivate), uintptr(device),
		uintptr(unsafe.Pointer(&idEndpointVolume)), classContextAll, 0, uintptr(unsafe.Pointer(&volume)))
	if err := hresult("open the speaker volume", result); err != nil {
		return nil, err
	}
	return volume, nil
}

func setVolume(volume unsafe.Pointer, level float32) error {
	var eventContext syscall.GUID
	return hresult("set the speaker volume", setScalar(method(volume, volumeSetScalar), volume, math.Float32bits(level), &eventContext))
}

func setMute(volume unsafe.Pointer, mute int32) error {
	var eventContext syscall.GUID
	result, _, _ := syscall.SyscallN(method(volume, volumeSetMute), uintptr(volume), uintptr(mute), uintptr(unsafe.Pointer(&eventContext)))
	return hresult("set the speaker mute", result)
}

func volumeLevel(volume unsafe.Pointer) (float32, error) {
	var level float32
	result, _, _ := syscall.SyscallN(method(volume, volumeGetScalar), uintptr(volume), uintptr(unsafe.Pointer(&level)))
	return level, hresult("read the speaker volume", result)
}

func playSpeakers(ctx context.Context, path string, level float32, length time.Duration) (err error) {
	name, err := syscall.UTF16PtrFromString(path)
	if err != nil {
		return err
	}
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	result, _, _ := procCoInitializeEx.Call(0, multithreadedModel)
	if err := hresult("start COM", result); err != nil {
		return err
	}
	defer procCoUninitialize.Call()
	volume, err := endpointVolume()
	if err != nil {
		return err
	}
	defer release(volume)

	previous, err := volumeLevel(volume)
	if err != nil {
		return err
	}
	var muted int32
	result, _, _ = syscall.SyscallN(method(volume, volumeGetMute), uintptr(volume), uintptr(unsafe.Pointer(&muted)))
	if err := hresult("read the speaker mute", result); err != nil {
		return err
	}
	restore, err := undoable(func() (func() error, error) {
		back := func() error { return errors.Join(setVolume(volume, previous), setMute(volume, muted)) }
		return back, errors.Join(setVolume(volume, level), setMute(volume, 0))
	})
	if err != nil {
		return err
	}
	defer func() { err = errors.Join(err, restore()) }()
	set, err := volumeLevel(volume)
	if err != nil {
		return err
	}
	if math.Abs(float64(set-level)) > 0.02 {
		return fmt.Errorf("desktopinput: the speakers are at %.2f after asking for %.2f", set, level)
	}

	// The player is synchronous, so its result says whether the sound played; it has its own thread.
	played := make(chan error, 1)
	started := time.Now()
	go func() {
		runtime.LockOSThread()
		defer runtime.UnlockOSThread()
		ok, _, callErr := procPlaySoundW.Call(uintptr(unsafe.Pointer(name)), 0, soundFile|soundSync|soundNoDefault)
		if ok == 0 {
			played <- fmt.Errorf("desktopinput: %s did not play: %v", path, callErr)
			return
		}
		played <- nil
	}()
	// Muting silences at once, whether or not the player obeys the stop.
	stop := func(cause error) error {
		muteErr := setMute(volume, 1)
		go procPlaySoundW.Call(0, 0, 0)
		select {
		case <-played:
			return errors.Join(cause, muteErr)
		case <-time.After(length + playOverrun):
			return errors.Join(cause, muteErr, errors.New("desktopinput: the player did not stop"))
		}
	}
	select {
	case err := <-played:
		if took := time.Since(started); err == nil && took < length-playEarly {
			return fmt.Errorf("desktopinput: %s ended after %s of %s", path, took, length)
		}
		return err
	case <-ctx.Done():
		return stop(context.Cause(ctx))
	case <-time.After(length + playOverrun):
		return stop(fmt.Errorf("desktopinput: %s was still playing %s after its end", path, playOverrun))
	}
}
