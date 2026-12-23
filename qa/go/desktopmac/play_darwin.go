//go:build darwin

package desktopmac

import (
	"errors"
	"os"
	"os/exec"
)

// PlayAudio plays path on the default output and waits for the player to end. As in Rust, a
// non-zero exit is not an error: check the returned state's Success.
func PlayAudio(path string) (*os.ProcessState, error) {
	cmd := exec.Command("/usr/bin/afplay", path)
	err := cmd.Run()
	var exit *exec.ExitError
	if err != nil && !errors.As(err, &exit) {
		return nil, err
	}
	return cmd.ProcessState, nil
}
