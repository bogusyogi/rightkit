//go:build windows

package daemon

import (
	"path/filepath"
	"syscall"
)

// platformDefaultBase is <profile>\AppData\Local with <profile> from the process token
// (GetUserProfileDirectoryW), never from %USERPROFILE% or %LOCALAPPDATA%, as suite.rs does.
func platformDefaultBase() (string, error) {
	tok, err := syscall.OpenCurrentProcessToken()
	if err != nil {
		return "", err
	}
	defer tok.Close()
	profile, err := tok.GetUserProfileDirectory()
	if err != nil {
		return "", err
	}
	return filepath.Join(profile, "AppData", "Local"), nil
}
