//go:build unix

package fixture

import (
	"os"
	"syscall"
)

func ownLike(reference string, paths ...string) {
	info, err := os.Stat(reference)
	if err != nil {
		return
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok || os.Geteuid() != 0 {
		return
	}
	for _, path := range paths {
		os.Lchown(path, int(stat.Uid), int(stat.Gid))
	}
}
