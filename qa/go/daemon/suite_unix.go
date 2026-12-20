//go:build unix

package daemon

import (
	"errors"
	"os/user"
	"path/filepath"
	"runtime"
)

// platformDefaultBase is ~/Library/Application Support on macOS and ~/.local/share elsewhere,
// with the home from the account database (os/user), not from $HOME.
func platformDefaultBase() (string, error) {
	u, err := user.Current()
	if err != nil {
		return "", err
	}
	if u.HomeDir == "" {
		return "", errors.New("no home directory for the current account")
	}
	if runtime.GOOS == "darwin" {
		return filepath.Join(u.HomeDir, "Library", "Application Support"), nil
	}
	return filepath.Join(u.HomeDir, ".local", "share"), nil
}
