//go:build windows

package liveapp

import (
	"errors"
	"syscall"
	"unsafe"
)

// localDataBase is FOLDERID_LocalAppData, asked of the system as the Rust code does.
func localDataBase() (string, error) {
	id := syscall.GUID{Data1: 0xF1B32785, Data2: 0x6FBA, Data3: 0x4FCF,
		Data4: [8]byte{0x9D, 0x55, 0x7B, 0x8E, 0x7F, 0x15, 0x70, 0x91}}
	var out *uint16
	hr, _, _ := syscall.NewLazyDLL("shell32.dll").NewProc("SHGetKnownFolderPath").Call(
		uintptr(unsafe.Pointer(&id)), 0, 0, uintptr(unsafe.Pointer(&out)))
	defer syscall.NewLazyDLL("ole32.dll").NewProc("CoTaskMemFree").Call(uintptr(unsafe.Pointer(out)))
	if hr != 0 || out == nil {
		return "", errors.New("the local application data folder is unavailable")
	}
	length := 0
	for *(*uint16)(unsafe.Add(unsafe.Pointer(out), length*2)) != 0 {
		length++
	}
	return syscall.UTF16ToString(unsafe.Slice(out, length)), nil
}
