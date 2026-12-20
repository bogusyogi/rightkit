//go:build darwin && cgo

package owner

/*
#include <sys/acl.h>
#include <errno.h>

// rk_acl_has_allow reads the extended ACL of fd, as crates/rightkit-fs/src/acl.rs does.
// It returns 1 when the ACL has an entry that is not a deny entry (an entry whose type cannot
// be read counts as allow), 0 when there is no ACL or its filesystem cannot hold one, and the
// negated errno on any other failure. Darwin's acl_get_entry returns 0 for an entry and
// nonzero after the last one (not the POSIX/Linux 1 and 0).
static int rk_acl_has_allow(int fd) {
	acl_t acl = acl_get_fd_np(fd, ACL_TYPE_EXTENDED);
	if (acl == NULL) {
		int e = errno;
		if (e == ENOENT || e == ENOTSUP || e == EOPNOTSUPP) {
			return 0;
		}
		return e != 0 ? -e : -EIO;
	}
	int found = 0;
	int which = ACL_FIRST_ENTRY;
	acl_entry_t entry;
	while (acl_get_entry(acl, which, &entry) == 0) {
		acl_tag_t tag;
		if (acl_get_tag_type(entry, &tag) != 0 || tag != ACL_EXTENDED_DENY) {
			found = 1;
			break;
		}
		which = ACL_NEXT_ENTRY;
	}
	acl_free(acl);
	return found;
}
*/
import "C"

import (
	"errors"
	"fmt"
	"os"
	"syscall"
)

// checkPrivateACL refuses f when its ACL has any allow entry. macOS evaluates the ACL before the
// mode bits, so an allow entry (set or inherited from the parent) defeats an owner-only 0600.
// The check reads the already open descriptor; deny-only ACLs and files with no ACL pass.
func checkPrivateACL(f *os.File) error {
	conn, err := f.SyscallConn()
	if err != nil {
		return err
	}
	var rc C.int
	if err := conn.Control(func(fd uintptr) { rc = C.rk_acl_has_allow(C.int(fd)) }); err != nil {
		return err
	}
	switch {
	case rc < 0:
		return fmt.Errorf("the file's ACL cannot be read: %w", syscall.Errno(-int(rc)))
	case rc > 0:
		return errors.New("has an ACL allow entry (only deny entries keep it owner-only)")
	}
	return nil
}
