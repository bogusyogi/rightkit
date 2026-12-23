//go:build unix

package e2e

import (
	"os"
	"path/filepath"
	"syscall"
)

func chownLike(path string) {
	info, err := os.Stat(filepath.Dir(path))
	if err != nil {
		return
	}
	if stat, ok := info.Sys().(*syscall.Stat_t); ok {
		os.Lchown(path, int(stat.Uid), int(stat.Gid))
	}
}
