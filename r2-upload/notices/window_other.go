//go:build !windows

package notices

import "os/exec"

func quiet(*exec.Cmd) {}
