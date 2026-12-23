//go:build !unix

package dogfood

import (
	"fmt"
	"os/exec"
	"strings"
)

func pidAlive(pid int) bool {
	if pid <= 0 {
		return false
	}
	out, err := exec.Command("tasklist", "/FI", fmt.Sprintf("PID eq %d", pid), "/NH", "/FO", "CSV").Output()
	return err == nil && strings.Contains(string(out), fmt.Sprintf("\"%d\"", pid))
}
