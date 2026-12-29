//go:build windows

package owner

import (
	"fmt"
	"os"
	"path/filepath"
)

func EnsurePass(app, keyVariable string) error {
	local := os.Getenv("LOCALAPPDATA")
	dir := filepath.Join(local, "RightKit", "owner-pass")
	for _, name := range []string{"pass.json", "pass.sig"} {
		if _, err := os.Stat(filepath.Join(dir, name)); err != nil {
			return fmt.Errorf("%w (%s is missing)", ErrNoPass, filepath.Join(dir, name))
		}
	}
	return nil
}
