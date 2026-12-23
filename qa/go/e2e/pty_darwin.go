//go:build darwin

package e2e

import (
	"bytes"
	"os"
	"syscall"
	"unsafe"
)

const (
	ioctlPTYGrant  = 0x20007454
	ioctlPTYUnlock = 0x20007452
	ioctlPTYName   = 0x40807453
)

func openPTY() (*os.File, *os.File, error) {
	master, err := os.OpenFile("/dev/ptmx", os.O_RDWR|syscall.O_NOCTTY|syscall.O_CLOEXEC, 0)
	if err != nil {
		return nil, nil, err
	}
	for _, request := range []uintptr{ioctlPTYGrant, ioctlPTYUnlock} {
		if _, _, errno := syscall.Syscall(syscall.SYS_IOCTL, master.Fd(), request, 0); errno != 0 {
			master.Close()
			return nil, nil, errno
		}
	}
	name := make([]byte, 128)
	if _, _, errno := syscall.Syscall(syscall.SYS_IOCTL, master.Fd(), ioctlPTYName, uintptr(unsafe.Pointer(&name[0]))); errno != 0 {
		master.Close()
		return nil, nil, errno
	}
	if end := bytes.IndexByte(name, 0); end >= 0 {
		name = name[:end]
	}
	slave, err := os.OpenFile(string(name), os.O_RDWR|syscall.O_NOCTTY, 0)
	if err != nil {
		master.Close()
		return nil, nil, err
	}
	return master, slave, nil
}

func setWinsize(file *os.File, rows, cols int) error {
	size := [4]uint16{uint16(rows), uint16(cols), 0, 0}
	if _, _, errno := syscall.Syscall(syscall.SYS_IOCTL, file.Fd(), syscall.TIOCSWINSZ, uintptr(unsafe.Pointer(&size))); errno != 0 {
		return errno
	}
	return nil
}
