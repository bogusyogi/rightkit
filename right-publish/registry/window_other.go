//go:build !windows

package registry

import "os/exec"

func hideWindow(*exec.Cmd) {}
