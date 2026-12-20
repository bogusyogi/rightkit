//go:build unix

package owner

import (
	"os"
	"os/user"
	"strings"
	"syscall"
)

// Per-OS pieces of the snapshot engine (snapshot*.go): Unix.

// snapRefuseReparse: only Windows has reparse points.
func snapRefuseReparse(path string, fi os.FileInfo) error { return nil }

// snapModeOf is mode_of: the permission bits, setuid/setgid/sticky included.
func snapModeOf(fi os.FileInfo) (uint32, bool) {
	if st, ok := fi.Sys().(*syscall.Stat_t); ok {
		return uint32(st.Mode) & 0o7777, true
	}
	return unixBits(fi.Mode()), true
}

func unixBits(m os.FileMode) uint32 {
	bits := uint32(m.Perm())
	if m&os.ModeSetuid != 0 {
		bits |= 0o4000
	}
	if m&os.ModeSetgid != 0 {
		bits |= 0o2000
	}
	if m&os.ModeSticky != 0 {
		bits |= 0o1000
	}
	return bits
}

func fileModeOfBits(bits uint32) os.FileMode {
	m := os.FileMode(bits & 0o777)
	if bits&0o4000 != 0 {
		m |= os.ModeSetuid
	}
	if bits&0o2000 != 0 {
		m |= os.ModeSetgid
	}
	if bits&0o1000 != 0 {
		m |= os.ModeSticky
	}
	return m
}

// snapApplyMode sets the Unix mode bits of path.
func snapApplyMode(path string, bits uint32) error { return os.Chmod(path, fileModeOfBits(bits)) }

func snapMakeSymlink(target, to string) error { return os.Symlink(target, to) }

// snapClearReadonly: nothing on Unix (the directory's mode decides, and clearing would widen it).
func snapClearReadonly(string) {}

// snapCreatePrivateNew exclusively creates an owner-only (0600) file; an existing file or link at
// path is an error.
func snapCreatePrivateNew(path string) (*os.File, error) {
	return os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
}

// snapMkdirPrivate creates one directory owner-only (0700).
func snapMkdirPrivate(path string) error { return os.Mkdir(path, 0o700) }

// snapRestrictDir makes an existing directory owner-only.
func snapRestrictDir(path string) error { return os.Chmod(path, 0o700) }

// snapAccountFolders is the account's folders from the password database, never the environment.
func snapAccountFolders() (snapFolders, error) {
	u, err := user.Current()
	if err != nil {
		return snapFolders{}, errf("cannot resolve the account home: %v", err)
	}
	if !strings.HasPrefix(u.HomeDir, "/") || hasDotDotElement(u.HomeDir) {
		return snapFolders{}, errf("cannot resolve the account home: %q is not an absolute path without `..`", u.HomeDir)
	}
	return snapFolders{Home: u.HomeDir}, nil
}
