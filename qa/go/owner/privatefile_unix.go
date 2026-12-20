//go:build unix

package owner

import (
	"errors"
	"io/fs"
	"os"
)

// writePrivateFile writes data to a new file created with mode 0600 (owner-only from the
// instant it exists). An existing file is replaced.
func writePrivateFile(path string, data []byte) error {
	if err := os.Remove(path); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return err
	}
	if _, err := f.Write(data); err != nil {
		_ = f.Close()
		return err
	}
	return f.Close()
}
