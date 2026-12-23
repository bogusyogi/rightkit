//go:build !unix

package e2e

import (
	"os"
	"os/exec"
)

func controllingTerminal(cmd *exec.Cmd) {}

func chownFile(file *os.File, account *Account) {}
