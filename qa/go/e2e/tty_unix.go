//go:build unix

package e2e

import (
	"os"
	"os/exec"
)

func controllingTerminal(cmd *exec.Cmd) {
	cmd.SysProcAttr.Setsid = true
	cmd.SysProcAttr.Setctty = true
	cmd.SysProcAttr.Ctty = 0
}

func chownFile(file *os.File, account *Account) {
	file.Chown(account.UID, account.GID)
}
