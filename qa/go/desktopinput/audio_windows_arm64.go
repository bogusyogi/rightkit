package desktopinput

import (
	"syscall"
	"unsafe"
)

// floatCallAddr is the address of the trampoline in float_windows_arm64.s.
var floatCallAddr uintptr

// setScalar calls (this, float, *GUID). On arm64 the float goes in s0, which a system call from Go
// does not load, so the call goes through a trampoline.
func setScalar(fn uintptr, this unsafe.Pointer, bits uint32, eventContext *syscall.GUID) uintptr {
	result, _, _ := syscall.SyscallN(floatCallAddr, uintptr(this), fn, uintptr(bits), uintptr(unsafe.Pointer(eventContext)))
	return result
}
