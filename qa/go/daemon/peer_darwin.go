//go:build darwin

package daemon

import (
	"fmt"
	"net"
	"syscall"
	"unsafe"
)

const (
	solLocal      = 0 // SOL_LOCAL (sys/un.h)
	localPeercred = 1 // LOCAL_PEERCRED (sys/un.h)
	xucredVersion = 0 // XUCRED_VERSION (sys/ucred.h)
)

// xucred mirrors struct xucred from sys/ucred.h: u_int cr_version; uid_t cr_uid;
// short cr_ngroups; gid_t cr_groups[NGROUPS (16)]. Size 76 bytes on every Darwin ABI.
type xucred struct {
	version uint32
	uid     uint32
	ngroups int16
	groups  [16]uint32
}

// verifyServerIsCurrentUser reads the kernel's record of who is on the other end of the
// connected socket (LOCAL_PEERCRED) and requires it to be this process's effective user, the
// same guarantee as the Rust getpeereid check. syscall has no wrapper for this option, so it
// calls getsockopt directly.
func verifyServerIsCurrentUser(c *net.UnixConn, _ string) error {
	raw, err := c.SyscallConn()
	if err != nil {
		return err
	}
	var cred xucred
	size := uint32(unsafe.Sizeof(cred))
	var errno syscall.Errno
	if err := raw.Control(func(fd uintptr) {
		_, _, errno = syscall.Syscall6(syscall.SYS_GETSOCKOPT, fd, solLocal, localPeercred,
			uintptr(unsafe.Pointer(&cred)), uintptr(unsafe.Pointer(&size)), 0)
	}); err != nil {
		return err
	}
	if errno != 0 {
		return errno
	}
	if size != uint32(unsafe.Sizeof(cred)) || cred.version != xucredVersion {
		return fmt.Errorf("unexpected peer credential (version %d, %d bytes)", cred.version, size)
	}
	if cred.uid != currentUID() {
		return fmt.Errorf("the host of the endpoint runs as uid %d, not the current user", cred.uid)
	}
	return nil
}
