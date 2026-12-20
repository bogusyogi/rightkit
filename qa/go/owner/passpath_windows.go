//go:build windows

package owner

import (
	"path/filepath"
	"syscall"
	"unsafe"
)

// folderIDLocalAppData is FOLDERID_LocalAppData {F1B32785-6FBA-4FCF-9D55-7B8E7F157091}.
var folderIDLocalAppData = syscall.GUID{
	Data1: 0xF1B32785, Data2: 0x6FBA, Data3: 0x4FCF,
	Data4: [8]byte{0x9D, 0x55, 0x7B, 0x8E, 0x7F, 0x15, 0x70, 0x91},
}

// ownerPassDir is pass_path on Windows: <LocalAppData known folder>\RightKit\owner-pass, asked of
// SHGetKnownFolderPath as the Rust code does (the environment variable is not trusted).
func ownerPassDir() (string, bool) {
	shell32 := syscall.NewLazyDLL("shell32.dll")
	ole32 := syscall.NewLazyDLL("ole32.dll")
	var out *uint16
	hr, _, _ := shell32.NewProc("SHGetKnownFolderPath").Call(
		uintptr(unsafe.Pointer(&folderIDLocalAppData)), 0, 0, uintptr(unsafe.Pointer(&out)))
	if out == nil {
		return "", false
	}
	defer ole32.NewProc("CoTaskMemFree").Call(uintptr(unsafe.Pointer(out)))
	if hr != 0 {
		return "", false
	}
	n := 0
	for *(*uint16)(unsafe.Add(unsafe.Pointer(out), n*2)) != 0 {
		n++
	}
	base := syscall.UTF16ToString(unsafe.Slice(out, n))
	if base == "" {
		return "", false
	}
	return filepath.Join(base, "RightKit", "owner-pass"), true
}
