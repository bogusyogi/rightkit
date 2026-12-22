package plugininstall

import (
	"fmt"
	"os"
	"path/filepath"
	"time"
)

// lockPatience is longer than a registration of every harness takes.
const lockPatience = 5 * time.Minute

func defaultLockFile() string {
	dir, err := os.UserCacheDir()
	if err != nil {
		return ""
	}
	return filepath.Join(dir, "rightkit", "plugin-install.lock")
}

// lockWait takes the lock that keeps two products from writing one harness's
// files at the same time. The system frees it when its holder ends.
func lockWait(path string, patience time.Duration) (release func(), err error) {
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return nil, err
	}
	for end := time.Now().Add(patience); ; time.Sleep(100 * time.Millisecond) {
		file, err := lockOpen(path)
		if err == nil {
			return func() { lockClose(file, path) }, nil
		}
		if time.Now().After(end) {
			return nil, fmt.Errorf("another plugin registration has held %s for %s: %w", path, patience, err)
		}
	}
}
