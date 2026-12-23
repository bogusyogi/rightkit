//go:build linux

package owner

import (
	"os/exec"
	"syscall"
)

// sessionEnv is the display and session bus of SharedXSession(variable); none when variable is "".
func sessionEnv(variable string) ([]EnvPair, error) {
	if variable == "" {
		return nil, nil
	}
	s, err := SharedXSession(variable)
	if err != nil {
		return nil, err
	}
	env := []EnvPair{{"DISPLAY", s.Display}, {"DBUS_SESSION_BUS_ADDRESS", s.BusAddress}, {"GDK_BACKEND", "x11"}}
	if s.RuntimeDir != "" {
		env = append(env, EnvPair{"XDG_RUNTIME_DIR", s.RuntimeDir})
	}
	return env, nil
}

// startDirect starts an app that runs as this process's child; with dieWithRunner it is killed
// when the runner dies.
func startDirect(cmd *exec.Cmd, dieWithRunner bool) (ch *child, err error) {
	if !dieWithRunner {
		return startChild(cmd)
	}
	cmd.SysProcAttr.Pdeathsig = syscall.SIGKILL
	OnSpawnThread(func() { ch, err = startChild(cmd) })
	return ch, err
}
