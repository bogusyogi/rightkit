//go:build !windows

package syncserver_test

import (
	"errors"
	"os"
	"syscall"
	"testing"
)

func ranInPrivateConsole(*testing.T) bool { return false }

func requestShutdown(p *os.Process) error { return p.Signal(syscall.SIGTERM) }

func platformClose(err error) bool {
	return errors.Is(err, syscall.ECONNRESET) || errors.Is(err, syscall.EPIPE)
}
