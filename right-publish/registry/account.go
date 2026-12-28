package registry

import (
	"fmt"
	"os/exec"
	"os/user"
	"runtime"
	"strings"
	"time"
)

// accountHome is the signed-in account's own folder: a chat runs with another HOME, where Gate and the sign-ins are not.
func accountHome() (string, error) {
	me, err := user.Current()
	if err != nil {
		return "", err
	}
	return me.HomeDir, nil
}

func keychainToken(service string) (string, error) {
	if runtime.GOOS != "darwin" {
		return "", fmt.Errorf("the token %s is kept only in the Mac's keychain", service)
	}
	cmd := exec.Command("/usr/bin/security", "find-generic-password", "-s", service, "-w")
	timer := time.AfterFunc(time.Minute, func() { _ = cmd.Process.Kill() })
	defer timer.Stop()
	out, err := cmd.Output()
	token := strings.TrimSpace(string(out))
	if err != nil || token == "" {
		return "", fmt.Errorf("the keychain gave no token for %s: it is missing, locked, or waiting for an approval", service)
	}
	return token, nil
}
