package e2e

import (
	"os"
	"path/filepath"
)

func EnsureDir(dir string) {
	if _, err := os.Stat(dir); err == nil {
		return
	}
	EnsureDir(filepath.Dir(dir))
	if os.Mkdir(dir, 0o755) == nil {
		chownLike(dir)
	}
}

func WriteOwned(path string, data []byte) error {
	EnsureDir(filepath.Dir(path))
	if err := os.WriteFile(path, data, 0o644); err != nil {
		return err
	}
	chownLike(path)
	return nil
}

type FileSnapshot map[string][]byte

func SnapshotFiles(paths []string) FileSnapshot {
	saved := FileSnapshot{}
	for _, path := range paths {
		if data, err := os.ReadFile(path); err == nil {
			saved[path] = data
		} else {
			saved[path] = nil
		}
	}
	return saved
}

func RestoreFiles(saved FileSnapshot) {
	for path, data := range saved {
		if data == nil {
			os.Remove(path)
			continue
		}
		WriteOwned(path, data)
	}
}
