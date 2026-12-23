//go:build windows

package proc

import (
	"os/exec"
	"strconv"
	"syscall"
)

// Prepare keeps the child from opening a console window.
func Prepare(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true}
}

// KillTree ends the child and its descendants.
func KillTree(cmd *exec.Cmd) {
	if cmd == nil || cmd.Process == nil {
		return
	}
	kill := exec.Command("taskkill", "/PID", strconv.Itoa(cmd.Process.Pid), "/T", "/F")
	kill.SysProcAttr = &syscall.SysProcAttr{HideWindow: true}
	if err := kill.Run(); err != nil {
		_ = cmd.Process.Kill()
	}
}

// SignalName is always "" on Windows, which has no signals.
func SignalName(_ *exec.ExitError) string { return "" }
