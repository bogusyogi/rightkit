package pack

import (
	"fmt"
	"os"
	"syscall"
)

func nodeOf(path string) (node, error) {
	info, err := os.Stat(path)
	if err != nil {
		return node{}, err
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok {
		return node{}, fmt.Errorf("%s: cannot read its file number", path)
	}
	return node{number: uint32(stat.Ino), seconds: stat.Birthtimespec.Sec, nanos: stat.Birthtimespec.Nsec}, nil
}
