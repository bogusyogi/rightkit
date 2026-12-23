//go:build unix && !linux

package owner

import "os/exec"

func sessionEnv(string) ([]EnvPair, error) { return nil, nil }

func startDirect(cmd *exec.Cmd, _ bool) (*child, error) { return startChild(cmd) }
