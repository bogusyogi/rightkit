package r2upload

import (
	"encoding/binary"
	"strings"
	"syscall"
	"unicode/utf16"
	"unsafe"
)

// credential is CREDENTIALW from wincred.h.
type credential struct {
	flags, kind         uint32
	target, comment     *uint16
	written             syscall.Filetime
	size                uint32
	secret              *byte
	persist, attributes uint32
	list                uintptr
	alias, user         *uint16
}

// windowsCredential reads one entry of the signed-in person's Credential Manager. Over SSH Windows gives none.
func windowsCredential(service, account string) string {
	library := syscall.NewLazyDLL("advapi32.dll")
	target, err := syscall.UTF16PtrFromString(service + "/" + account[strings.LastIndex(account, `\\`)+1:])
	if err != nil {
		return ""
	}
	var found *credential
	if ok, _, _ := library.NewProc("CredReadW").Call(uintptr(unsafe.Pointer(target)), 1, 0, uintptr(unsafe.Pointer(&found))); ok == 0 {
		return ""
	}
	defer library.NewProc("CredFree").Call(uintptr(unsafe.Pointer(found)))
	secret := unsafe.Slice(found.secret, found.size)
	if len(secret) < 2 || secret[1] != 0 {
		return string(secret)
	}
	var units []uint16
	for ; len(secret) >= 2; secret = secret[2:] {
		units = append(units, binary.LittleEndian.Uint16(secret))
	}
	return string(utf16.Decode(units))
}
