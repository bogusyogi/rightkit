//go:build darwin

package owner

import (
	"encoding/binary"
	"errors"
	"fmt"
	"os"
	"syscall"
	"unsafe"
)

const (
	attrBitmapCount         = 5          // ATTR_BIT_MAP_COUNT (sys/attr.h)
	attrCmnExtendedSecurity = 0x00400000 // ATTR_CMN_EXTENDED_SECURITY (sys/attr.h)
	fsoptReportFullsize     = 4          // FSOPT_REPORT_FULLSIZE (sys/attr.h)

	filesecMagic    = 0x012cc16d // KAUTH_FILESEC_MAGIC (sys/kauth.h)
	filesecHeader   = 44         // offsetof(struct kauth_filesec, fsec_acl.acl_ace)
	filesecCountAt  = 36         // offsetof(struct kauth_filesec, fsec_acl.acl_entrycount)
	filesecNoACL    = 0xffffffff // KAUTH_FILESEC_NOACL
	aceSize         = 24         // sizeof(struct kauth_ace)
	aceFlagsAt      = 16         // offsetof(struct kauth_ace, ace_flags)
	aceKindMask     = 0xf        // KAUTH_ACE_KINDMASK
	aceKindDeny     = 2          // KAUTH_ACE_DENY
	filesecMaxACEs  = 128        // KAUTH_ACL_MAX_ENTRIES
	attrReplyBuffer = 4096
)

// attrlist mirrors struct attrlist from sys/attr.h.
type attrlist struct {
	bitmapcount uint16
	reserved    uint16
	commonattr  uint32
	volattr     uint32
	dirattr     uint32
	fileattr    uint32
	forkattr    uint32
}

// checkPrivateACL refuses f when its ACL has any entry that is not a deny entry, as
// crates/rightkit-fs/src/acl.rs does. macOS evaluates the ACL before the mode bits, so an allow
// entry (set or inherited from the parent) defeats an owner-only 0600. The check reads the already
// open descriptor with fgetattrlist, so it needs no cgo; deny-only ACLs and files with no ACL pass.
func checkPrivateACL(f *os.File) error {
	conn, err := f.SyscallConn()
	if err != nil {
		return err
	}
	req := attrlist{bitmapcount: attrBitmapCount, commonattr: attrCmnExtendedSecurity}
	buf := make([]byte, attrReplyBuffer)
	var errno syscall.Errno
	if err := conn.Control(func(fd uintptr) {
		_, _, errno = syscall.Syscall6(syscall.SYS_FGETATTRLIST, fd,
			uintptr(unsafe.Pointer(&req)), uintptr(unsafe.Pointer(&buf[0])), uintptr(len(buf)),
			fsoptReportFullsize, 0)
	}); err != nil {
		return err
	}
	switch errno {
	case 0:
	case syscall.ENOTSUP:
		return nil // the filesystem cannot hold an ACL
	default:
		return fmt.Errorf("the file's ACL cannot be read: %w", errno)
	}
	return checkFilesec(buf)
}

// checkFilesec validates the fgetattrlist reply for ATTR_CMN_EXTENDED_SECURITY and refuses it
// when it holds any ACL entry that is not a deny entry. The reply is a uint32 total length, then
// an attrreference (int32 offset relative to its own position, uint32 size) to a kauth_filesec.
func checkFilesec(buf []byte) error {
	invalid := errors.New("the file's ACL reply is invalid")
	if len(buf) < 12 {
		return invalid
	}
	total := int64(binary.LittleEndian.Uint32(buf[0:]))
	if total < 12 || total > int64(len(buf)) {
		return invalid
	}
	start := 4 + int64(int32(binary.LittleEndian.Uint32(buf[4:])))
	size := int64(binary.LittleEndian.Uint32(buf[8:]))
	if start < 12 || start > total || size > total-start {
		return invalid
	}
	if size == 0 {
		return nil // no ACL
	}
	if size < filesecHeader {
		return invalid
	}
	sec := buf[start : start+size]
	if binary.LittleEndian.Uint32(sec[0:]) != filesecMagic {
		return invalid
	}
	count := binary.LittleEndian.Uint32(sec[filesecCountAt:])
	if count == filesecNoACL {
		return nil
	}
	if count > filesecMaxACEs || size != filesecHeader+int64(count)*aceSize {
		return invalid
	}
	for i := int64(0); i < int64(count); i++ {
		flags := binary.LittleEndian.Uint32(sec[filesecHeader+i*aceSize+aceFlagsAt:])
		if flags&aceKindMask != aceKindDeny {
			return errors.New("has an ACL allow entry (only deny entries keep it owner-only)")
		}
	}
	return nil
}
