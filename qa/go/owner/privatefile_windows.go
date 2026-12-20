//go:build windows

package owner

import (
	"errors"
	"io"
	"io/fs"
	"os"
	"runtime"
	"syscall"
	"unsafe"
)

var (
	advapi32                = syscall.NewLazyDLL("advapi32.dll")
	procConvertStringSDToSD = advapi32.NewProc("ConvertStringSecurityDescriptorToSecurityDescriptorW")
	procGetSecurityInfo     = advapi32.NewProc("GetSecurityInfo")
	procEqualSid            = advapi32.NewProc("EqualSid")
	procIsValidSid          = advapi32.NewProc("IsValidSid")
	procIsValidAcl          = advapi32.NewProc("IsValidAcl")
	procGetAce              = advapi32.NewProc("GetAce")
	procGetVolumeInfoHandle = syscall.NewLazyDLL("kernel32.dll").NewProc("GetVolumeInformationByHandleW")
)

// maxPrivateRead bounds what readPrivateFile reads; a token file is a few lines.
const maxPrivateRead = 1 << 16

const (
	seFileObject          = 1
	ownerSecurityInfo     = 0x1
	daclSecurityInfo      = 0x4
	filePersistentACLs    = 0x8
	seGroupEnabled        = 0x4
	seGroupOwner          = 0x8
	seGroupUseForDenyOnly = 0x10
	inheritOnlyACE        = 0x08
	aceHeaderSize         = 8 // type, flags, size and the access mask; the trustee SID follows
	sidHeaderSize         = 8 // revision, sub-authority count and the 48-bit authority
	maxSIDSize            = sidHeaderSize + 4*15
	aclAceCountOffset     = 4
)

// writePrivateFile writes data to a new file whose DACL is protected and grants GENERIC_ALL to
// the current user and nobody else (SDDL "D:P(A;;GA;;;<user SID>)"), set at creation so no
// broader ACL ever exists, as rightkit_fs::private::write_private_file does. An existing file is
// replaced.
func writePrivateFile(path string, data []byte) error {
	tok, err := syscall.OpenCurrentProcessToken()
	if err != nil {
		return err
	}
	defer tok.Close()
	u, err := tok.GetTokenUser()
	if err != nil {
		return err
	}
	sid, err := u.User.Sid.String()
	if err != nil {
		return err
	}
	sddl, err := syscall.UTF16PtrFromString("D:P(A;;GA;;;" + sid + ")")
	if err != nil {
		return err
	}
	var sd uintptr
	r, _, callErr := procConvertStringSDToSD.Call(uintptr(unsafe.Pointer(sddl)), 1, uintptr(unsafe.Pointer(&sd)), 0)
	if r == 0 {
		return callErr
	}
	defer syscall.LocalFree(syscall.Handle(sd))
	sa := syscall.SecurityAttributes{SecurityDescriptor: sd}
	sa.Length = uint32(unsafe.Sizeof(sa))

	if err := os.Remove(path); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	name, err := syscall.UTF16PtrFromString(path)
	if err != nil {
		return err
	}
	h, err := syscall.CreateFile(name, syscall.GENERIC_WRITE, 0, &sa, syscall.CREATE_NEW, syscall.FILE_ATTRIBUTE_NORMAL, 0)
	if err != nil {
		return err
	}
	f := os.NewFile(uintptr(h), path)
	if _, err := f.Write(data); err != nil {
		_ = f.Close()
		return err
	}
	return f.Close()
}

// readPrivateFile reads a file only if it is private to this account, as
// rightkit_fs::private::verify_owner_only (the tolerant form) decides. The file is opened once
// without following a reparse point and every check is made on that open handle, so it cannot
// be swapped between the check and the read: it must be a regular file on a volume with
// persistent ACLs, owned by the token user (or an enabled owner-capable, non-broad token
// group), with a DACL whose every allow ACE names the token user, SYSTEM, Administrators or an
// inherit-only CREATOR OWNER. A missing DACL, an ACE type not understood and a malformed ACE
// are refused; deny ACEs cannot widen access and are ignored.
func readPrivateFile(path string) ([]byte, error) {
	name, err := syscall.UTF16PtrFromString(path)
	if err != nil {
		return nil, err
	}
	h, err := syscall.CreateFile(name, syscall.GENERIC_READ, syscall.FILE_SHARE_READ|syscall.FILE_SHARE_WRITE|syscall.FILE_SHARE_DELETE,
		nil, syscall.OPEN_EXISTING, syscall.FILE_FLAG_BACKUP_SEMANTICS|syscall.FILE_FLAG_OPEN_REPARSE_POINT, 0)
	if err != nil {
		return nil, err
	}
	f := os.NewFile(uintptr(h), path)
	defer f.Close()
	if err := verifyPrivateHandle(h); err != nil {
		return nil, err
	}
	return io.ReadAll(io.LimitReader(f, maxPrivateRead))
}

// verifyPrivateHandle makes the checks of readPrivateFile on an open handle.
func verifyPrivateHandle(h syscall.Handle) error {
	var info syscall.ByHandleFileInformation
	if err := syscall.GetFileInformationByHandle(h, &info); err != nil {
		return err
	}
	if info.FileAttributes&(syscall.FILE_ATTRIBUTE_REPARSE_POINT|syscall.FILE_ATTRIBUTE_DIRECTORY) != 0 {
		return errors.New("not a regular file (a symlink, reparse point or directory)")
	}
	if t, err := syscall.GetFileType(h); err != nil || t != syscall.FILE_TYPE_DISK {
		return errors.New("not a regular file")
	}
	var volume uint32
	if r, _, err := procGetVolumeInfoHandle.Call(uintptr(h), 0, 0, 0, 0, uintptr(unsafe.Pointer(&volume)), 0, 0); r == 0 {
		return err
	}
	if volume&filePersistentACLs == 0 {
		return errors.New("the volume has no persistent ACLs, so its files cannot be private")
	}

	tok, err := syscall.OpenCurrentProcessToken()
	if err != nil {
		return err
	}
	defer tok.Close()
	tu, err := tok.GetTokenUser()
	if err != nil {
		return err
	}
	groups, err := tokenGroups(tok)
	if err != nil {
		return err
	}
	user := unsafe.Pointer(tu.User.Sid)

	var owner, dacl, sd unsafe.Pointer
	if r, _, _ := procGetSecurityInfo.Call(uintptr(h), seFileObject, ownerSecurityInfo|daclSecurityInfo,
		uintptr(unsafe.Pointer(&owner)), 0, uintptr(unsafe.Pointer(&dacl)), 0, uintptr(unsafe.Pointer(&sd))); r != 0 {
		return syscall.Errno(r)
	}
	defer syscall.LocalFree(syscall.Handle(uintptr(sd)))

	trusted := ownerTrusted(owner, user, groups)
	runtime.KeepAlive(groups) // the group SIDs live in the same buffer as the slice
	if !trusted {
		return errors.New("owned by another user")
	}
	return verifyDACL(dacl, user)
}

// tokenGroupsHeader is the TOKEN_GROUPS layout: a count, then (aligned) an array of SID and
// attributes whose SID pointers point into the same buffer.
type tokenGroupsHeader struct {
	GroupCount uint32
	Groups     [1]syscall.SIDAndAttributes
}

// tokenGroups returns the token's groups via GetTokenInformation(TokenGroups). The slice and
// the SIDs it points at share one buffer that the slice keeps alive. The buffer is uint64-backed
// so the header and the array are aligned, and the count is checked against the returned size.
func tokenGroups(tok syscall.Token) ([]syscall.SIDAndAttributes, error) {
	const maxTries = 3 // a retry with the size the call asked for normally suffices
	n := uint32(512)
	for try := 0; try < maxTries; try++ {
		buf := make([]uint64, (n+7)/8)
		p := (*byte)(unsafe.Pointer(&buf[0]))
		err := syscall.GetTokenInformation(tok, syscall.TokenGroups, p, uint32(len(buf))*8, &n)
		if err == syscall.ERROR_INSUFFICIENT_BUFFER && n > uint32(len(buf))*8 {
			continue
		}
		if err != nil {
			return nil, err
		}
		offset := unsafe.Offsetof(tokenGroupsHeader{}.Groups)
		if uintptr(n) < offset || uintptr(n) > uintptr(len(buf))*8 {
			return nil, errors.New("token groups: invalid size returned")
		}
		count := uint64(*(*uint32)(unsafe.Pointer(&buf[0])))
		if count == 0 {
			return nil, nil
		}
		if count > (uint64(n)-uint64(offset))/uint64(unsafe.Sizeof(syscall.SIDAndAttributes{})) {
			return nil, errors.New("token groups: count exceeds the returned size")
		}
		return unsafe.Slice((*syscall.SIDAndAttributes)(unsafe.Add(unsafe.Pointer(&buf[0]), offset)), int(count)), nil
	}
	return nil, syscall.ERROR_INSUFFICIENT_BUFFER
}

// ownerTrusted is owner_matches_token: the token user, or an enabled, owner-capable, not
// deny-only token group that is not one of the broad well-known groups.
func ownerTrusted(owner, user unsafe.Pointer, groups []syscall.SIDAndAttributes) bool {
	if owner == nil || user == nil {
		return false
	}
	if equalSid(owner, user) {
		return true
	}
	authority, subs, ok := sidParts(owner, maxSIDSize)
	if !ok || (authority == 1 && sameSubs(subs, 0)) || (authority == 2 && sameSubs(subs, 0)) ||
		(authority == 5 && (sameSubs(subs, 4) || sameSubs(subs, 11) || sameSubs(subs, 32, 545))) {
		return false
	}
	for _, g := range groups {
		if equalSid(owner, unsafe.Pointer(g.Sid)) && g.Attributes&seGroupEnabled != 0 &&
			g.Attributes&seGroupOwner != 0 && g.Attributes&seGroupUseForDenyOnly == 0 {
			return true
		}
	}
	return false
}

// verifyDACL is tolerant_dacl_verdict: every allow ACE must name an acceptable trustee.
func verifyDACL(dacl, user unsafe.Pointer) error {
	if dacl == nil {
		return errors.New("has no DACL, which grants everyone access")
	}
	if r, _, _ := procIsValidAcl.Call(uintptr(dacl)); r == 0 {
		return errors.New("has a malformed DACL")
	}
	count := int(*(*uint16)(unsafe.Add(dacl, aclAceCountOffset)))
	for i := 0; i < count; i++ {
		var ace unsafe.Pointer
		if r, _, _ := procGetAce.Call(uintptr(dacl), uintptr(i), uintptr(unsafe.Pointer(&ace))); r == 0 || ace == nil {
			return errors.New("has an unreadable DACL entry")
		}
		aceType := *(*uint8)(ace)
		flags := *(*uint8)(unsafe.Add(ace, 1))
		size := int(*(*uint16)(unsafe.Add(ace, 2)))
		switch aceType {
		case 1, 6, 10, 12: // deny types cannot widen access
			continue
		case 0, 9: // allow and allow-callback: the trustee SID follows the access mask
		default:
			return errors.New("has a DACL entry of a type that is not understood")
		}
		if size < aceHeaderSize+sidHeaderSize {
			return errors.New("has a malformed DACL entry")
		}
		sid := unsafe.Add(ace, aceHeaderSize)
		authority, subs, ok := sidParts(sid, size-aceHeaderSize)
		if !ok {
			return errors.New("has a DACL entry with a malformed trustee")
		}
		switch {
		case equalSid(sid, user):
		case authority == 5 && (sameSubs(subs, 18) || sameSubs(subs, 32, 544)): // SYSTEM, Administrators
		case authority == 3 && sameSubs(subs, 0) && flags&inheritOnlyACE != 0: // CREATOR OWNER, inherit-only
		default:
			return errors.New("is reachable by another principal (its DACL has an allow entry for one)")
		}
	}
	return nil
}

func equalSid(a, b unsafe.Pointer) bool {
	r, _, _ := procEqualSid.Call(uintptr(a), uintptr(b))
	return r != 0
}

// sidParts reads the identifier authority and sub-authorities of a SID that must fit in avail
// bytes; ok is false for an invalid or oversized SID.
func sidParts(sid unsafe.Pointer, avail int) (authority uint64, subs []uint32, ok bool) {
	if avail < sidHeaderSize {
		return 0, nil, false
	}
	if r, _, _ := procIsValidSid.Call(uintptr(sid)); r == 0 {
		return 0, nil, false
	}
	n := int(*(*uint8)(unsafe.Add(sid, 1)))
	if n > 15 || sidHeaderSize+4*n > avail {
		return 0, nil, false
	}
	for i := 0; i < 6; i++ {
		authority = authority<<8 | uint64(*(*uint8)(unsafe.Add(sid, 2+i)))
	}
	for i := 0; i < n; i++ {
		subs = append(subs, *(*uint32)(unsafe.Add(sid, sidHeaderSize+4*i)))
	}
	return authority, subs, true
}

func sameSubs(got []uint32, want ...uint32) bool {
	if len(got) != len(want) {
		return false
	}
	for i := range got {
		if got[i] != want[i] {
			return false
		}
	}
	return true
}
