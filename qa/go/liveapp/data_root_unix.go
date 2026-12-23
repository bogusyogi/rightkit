//go:build !windows

package liveapp

import (
	"errors"
	"os/user"
	"path/filepath"
	"runtime"
)

// localDataBase is under the home of the account database, never $HOME.
func localDataBase() (string, error) {
	u, err := user.Current()
	if err != nil {
		return "", err
	}
	if !filepath.IsAbs(u.HomeDir) {
		return "", errors.New("the account home is unavailable or not absolute")
	}
	if runtime.GOOS == "darwin" {
		return filepath.Join(u.HomeDir, "Library", "Application Support"), nil
	}
	return filepath.Join(u.HomeDir, ".local", "share"), nil
}
