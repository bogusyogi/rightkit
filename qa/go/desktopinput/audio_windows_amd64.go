package desktopinput

import (
	"syscall"
	"unsafe"
)

// setScalar calls (this, float, *GUID). On amd64 the runtime copies the first arguments into the
// float registers too.
func setScalar(fn uintptr, this unsafe.Pointer, bits uint32, eventContext *syscall.GUID) uintptr {
	result, _, _ := syscall.SyscallN(fn, uintptr(this), uintptr(bits), uintptr(unsafe.Pointer(eventContext)))
	return result
}
