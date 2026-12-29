package journeys

import (
	"fmt"
	"os"
	"syscall"
	"unsafe"
)

var kernel = syscall.NewLazyDLL("kernel32.dll")

func osVersion() string {
	// The registry and GetVersion answer for compatibility modes; RtlGetVersion does not.
	var v struct {
		size, major, minor, build, platform uint32
		pack                                [128]uint16
	}
	v.size = uint32(unsafe.Sizeof(v))
	if status, _, _ := syscall.NewLazyDLL("ntdll.dll").NewProc("RtlGetVersion").Call(uintptr(unsafe.Pointer(&v))); status != 0 {
		return ""
	}
	return fmt.Sprintf("%d.%d.%d", v.major, v.minor, v.build)
}

// Services and programs started over SSH run in session 0, which has no desktop.
func loginSession() string {
	var id uint32
	if ok, _, _ := kernel.NewProc("ProcessIdToSessionId").Call(uintptr(os.Getpid()), uintptr(unsafe.Pointer(&id))); ok == 0 {
		return "unknown"
	}
	console, _, _ := kernel.NewProc("WTSGetActiveConsoleSessionId").Call()
	switch {
	case id == 0:
		return "service"
	case uintptr(id) == console:
		return "desktop"
	}
	return "remote-desktop"
}
