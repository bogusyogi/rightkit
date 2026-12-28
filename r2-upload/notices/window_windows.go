package notices

import (
	"os/exec"
	"syscall"
)

const noWindow = 0x08000000 // CREATE_NO_WINDOW

func quiet(command *exec.Cmd) {
	command.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: noWindow}
}
