//go:build darwin

package owner

import (
	"os/user"
	"path/filepath"
	"strings"
)

// ownerPassDir is pass_path on macOS: <account home>/Library/Application Support/RightKit/owner-pass.
// The account home is the password database's, as the Rust getpwuid_r reads it (os/user), and must
// be absolute.
func ownerPassDir() (string, bool) {
	u, err := user.Current()
	if err != nil || !strings.HasPrefix(u.HomeDir, "/") {
		return "", false
	}
	return filepath.Join(u.HomeDir, "Library", "Application Support", "RightKit", "owner-pass"), true
}
