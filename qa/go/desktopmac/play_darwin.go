//go:build darwin

package desktopmac

import (
	"os"
	"os/exec"
)

// PlayAudio plays path on the default output and waits for the player to end. A non-zero exit is
// an error, so a failed playback cannot be missed; the state is returned with it.
func PlayAudio(path string) (*os.ProcessState, error) {
	cmd := exec.Command("/usr/bin/afplay", path)
	err := cmd.Run()
	return cmd.ProcessState, err
}
