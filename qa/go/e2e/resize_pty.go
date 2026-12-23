//go:build linux || darwin

package e2e

import (
	"fmt"
	"os"
	"os/exec"
	"runtime"
	"strings"
	"syscall"
	"unsafe"
)

func childTTY(pid int) (string, error) {
	if runtime.GOOS == "linux" {
		return os.Readlink(fmt.Sprintf("/proc/%d/fd/0", pid))
	}
	out, err := exec.Command("ps", "-o", "tty=", "-p", fmt.Sprint(pid)).Output()
	if err != nil {
		return "", err
	}
	name := strings.TrimSpace(string(out))
	if name == "" || name == "??" {
		return "", fmt.Errorf("process %d has no terminal", pid)
	}
	return "/dev/" + name, nil
}

func ResizeTerminal(pid, rows, cols int) error {
	path, err := childTTY(pid)
	if err != nil {
		return err
	}
	file, err := os.OpenFile(path, os.O_RDWR|syscall.O_NOCTTY, 0)
	if err != nil {
		return err
	}
	defer file.Close()
	size := [4]uint16{uint16(rows), uint16(cols), 0, 0}
	if _, _, errno := syscall.Syscall(syscall.SYS_IOCTL, file.Fd(), syscall.TIOCSWINSZ, uintptr(unsafe.Pointer(&size))); errno != 0 {
		return errno
	}
	return syscall.Kill(-pid, syscall.SIGWINCH)
}
