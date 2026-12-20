//go:build linux

package daemon

import (
	"fmt"
	"net"
	"syscall"
)

// verifyServerIsCurrentUser reads the kernel's record of who is on the other end of the
// connected socket (SO_PEERCRED) and requires it to be this process's effective user.
func verifyServerIsCurrentUser(c *net.UnixConn, _ string) error {
	raw, err := c.SyscallConn()
	if err != nil {
		return err
	}
	var cred *syscall.Ucred
	var credErr error
	if err := raw.Control(func(fd uintptr) {
		cred, credErr = syscall.GetsockoptUcred(int(fd), syscall.SOL_SOCKET, syscall.SO_PEERCRED)
	}); err != nil {
		return err
	}
	if credErr != nil {
		return credErr
	}
	if cred.Uid != currentUID() {
		return fmt.Errorf("the host of the endpoint runs as uid %d, not the current user", cred.Uid)
	}
	return nil
}
