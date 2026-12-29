//go:build windows

package owner

import (
	"os"
	"syscall"
	"unsafe"
)

// Per-OS pieces of the snapshot engine (snapshot*.go): Windows.

// snapRefuseReparse is refuse_reparse: a symbolic link, junction or other reparse point is
// neither followed nor recreated, so the snapshot refuses to start.
func snapRefuseReparse(path string, fi os.FileInfo) error {
	reparse := fi.Mode()&(os.ModeSymlink|os.ModeIrregular) != 0
	if d, ok := fi.Sys().(*syscall.Win32FileAttributeData); ok && d.FileAttributes&syscall.FILE_ATTRIBUTE_REPARSE_POINT != 0 {
		reparse = true
	}
	if reparse {
		return errf("%s is a symbolic link, junction or other reparse point; the snapshot does not follow or recreate those on Windows, so it refuses to start", path)
	}
	return nil
}

// snapModeOf: Windows entries carry no Unix mode.
func snapModeOf(fi os.FileInfo) (uint32, bool) { return 0, false }

func snapApplyMode(path string, bits uint32) error { return nil }

func snapMakeSymlink(target, to string) error {
	return errf("cannot create symlink %s: not supported on this platform", to)
}

// snapClearReadonly: a read-only file cannot be replaced or deleted until the flag is cleared.
func snapClearReadonly(p string) {
	if fi, err := os.Lstat(p); err == nil && fi.Mode().Perm()&0o200 == 0 {
		_ = os.Chmod(p, 0o666)
	}
}

var (
	snapAdvapi32           = syscall.NewLazyDLL("advapi32.dll")
	snapConvertSDProc      = snapAdvapi32.NewProc("ConvertStringSecurityDescriptorToSecurityDescriptorW")
	snapShell32            = syscall.NewLazyDLL("shell32.dll")
	snapOle32              = syscall.NewLazyDLL("ole32.dll")
	snapKnownFolderProc    = snapShell32.NewProc("SHGetKnownFolderPath")
	snapCoTaskMemFreeProc  = snapOle32.NewProc("CoTaskMemFree")
	folderIDProfile        = syscall.GUID{Data1: 0x5E6C858F, Data2: 0x0E22, Data3: 0x4760, Data4: [8]byte{0x9A, 0xFE, 0xEA, 0x33, 0x17, 0xB6, 0x71, 0x73}}
	folderIDLocalAppData   = syscall.GUID{Data1: 0xF1B32785, Data2: 0x6FBA, Data3: 0x4FCF, Data4: [8]byte{0x9D, 0x55, 0x7B, 0x8E, 0x7F, 0x15, 0x70, 0x91}}
	folderIDRoamingAppData = syscall.GUID{Data1: 0x3EB685DB, Data2: 0x65F9, Data3: 0x4CF6, Data4: [8]byte{0xA0, 0x3A, 0xE3, 0xEF, 0x65, 0x72, 0x9F, 0x3D}}
)

// privateAttributes builds SECURITY_ATTRIBUTES whose DACL is protected and grants GENERIC_ALL to
// the current user only (as rightkit_fs::private does); free releases it.
func privateAttributes() (*syscall.SecurityAttributes, func(), error) {
	tok, err := syscall.OpenCurrentProcessToken()
	if err != nil {
		return nil, nil, err
	}
	defer tok.Close()
	u, err := tok.GetTokenUser()
	if err != nil {
		return nil, nil, err
	}
	sid, err := u.User.Sid.String()
	if err != nil {
		return nil, nil, err
	}
	sddl, err := syscall.UTF16PtrFromString("D:P(A;;GA;;;" + sid + ")")
	if err != nil {
		return nil, nil, err
	}
	var sd uintptr
	r, _, callErr := snapConvertSDProc.Call(uintptr(unsafe.Pointer(sddl)), 1, uintptr(unsafe.Pointer(&sd)), 0)
	if r == 0 {
		return nil, nil, callErr
	}
	sa := &syscall.SecurityAttributes{SecurityDescriptor: sd}
	sa.Length = uint32(unsafe.Sizeof(*sa))
	return sa, func() { _, _ = syscall.LocalFree(syscall.Handle(sd)) }, nil
}

// snapCreatePrivateNew exclusively creates a file whose security descriptor is owner-only from
// the instant it exists.
func snapCreatePrivateNew(path string) (*os.File, error) {
	sa, free, err := privateAttributes()
	if err != nil {
		return nil, err
	}
	defer free()
	name, err := syscall.UTF16PtrFromString(path)
	if err != nil {
		return nil, err
	}
	h, err := syscall.CreateFile(name, syscall.GENERIC_WRITE, 0, sa, syscall.CREATE_NEW, syscall.FILE_ATTRIBUTE_NORMAL, 0)
	if err != nil {
		return nil, &os.PathError{Op: "open", Path: path, Err: err}
	}
	return os.NewFile(uintptr(h), path), nil
}

// snapMkdirPrivate creates one directory with an owner-only security descriptor.
func snapMkdirPrivate(path string) error {
	sa, free, err := privateAttributes()
	if err != nil {
		return err
	}
	defer free()
	name, err := syscall.UTF16PtrFromString(path)
	if err != nil {
		return err
	}
	return syscall.CreateDirectory(name, sa)
}

// snapRestrictDir leaves an existing directory's ACL as it is.
func snapRestrictDir(path string) error { return nil }

func knownFolderPath(id *syscall.GUID) (string, bool) {
	var out *uint16
	hr, _, _ := snapKnownFolderProc.Call(uintptr(unsafe.Pointer(id)), 0, 0, uintptr(unsafe.Pointer(&out)))
	if out == nil {
		return "", false
	}
	defer snapCoTaskMemFreeProc.Call(uintptr(unsafe.Pointer(out)))
	if hr != 0 {
		return "", false
	}
	n := 0
	for *(*uint16)(unsafe.Add(unsafe.Pointer(out), n*2)) != 0 {
		n++
	}
	return syscall.UTF16ToString(unsafe.Slice(out, n)), true
}

// snapAccountFolders asks the known-folder API only, with no environment fallback.
func snapAccountFolders() (snapFolders, error) {
	var f snapFolders
	var ok bool
	if f.Home, ok = knownFolderPath(&folderIDProfile); !ok || !absoluteText(osWindows, f.Home) {
		return snapFolders{}, errf("cannot resolve the account home: the Profile known folder is unavailable or not absolute")
	}
	if f.Roaming, ok = knownFolderPath(&folderIDRoamingAppData); !ok || !absoluteText(osWindows, f.Roaming) {
		return snapFolders{}, errf("cannot resolve the data folders: the known-folder lookup for the data folder failed or was not absolute")
	}
	if f.Local, ok = knownFolderPath(&folderIDLocalAppData); !ok || !absoluteText(osWindows, f.Local) {
		return snapFolders{}, errf("cannot resolve the data folders: the known-folder lookup for the local folder failed or was not absolute")
	}
	return f, nil
}
