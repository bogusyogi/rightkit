//go:build unix

package owner

import (
	"errors"
	"io"
	"io/fs"
	"os"
	"syscall"
)

// maxPrivateRead bounds what readPrivateFile reads; a token file is a few lines.
const maxPrivateRead = 1 << 16

// writePrivateFile writes data to a new file created with mode 0600 (owner-only from the
// instant it exists). An existing file is replaced.
func writePrivateFile(path string, data []byte) error {
	if err := os.Remove(path); err != nil && !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
	if err != nil {
		return err
	}
	// On macOS an inherited ACL allow entry would expose the token whatever the mode says, so
	// the new file is checked, empty, before any byte is written; a refused file is removed.
	if err := checkPrivateACL(f); err != nil {
		_ = f.Close()
		_ = os.Remove(path)
		return err
	}
	if _, err := f.Write(data); err != nil {
		_ = f.Close()
		return err
	}
	return f.Close()
}

// readPrivateFile reads a file only if it is private to this account, as
// rightkit_fs::private::verify_owner_only decides. The file is opened once, never through a
// final symlink (O_NOFOLLOW) and without blocking on a FIFO, and every check is made on that
// open descriptor, so the file cannot be swapped between the check and the read: it must be a
// regular file, owned by the effective user, with no group or other mode bits, and on macOS no
// ACL allow entry (evaluated before the mode bits; see checkPrivateACL, which needs cgo).
func readPrivateFile(path string) ([]byte, error) {
	f, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	fi, err := f.Stat()
	if err != nil {
		return nil, err
	}
	if !fi.Mode().IsRegular() {
		return nil, errors.New("not a regular file")
	}
	st, ok := fi.Sys().(*syscall.Stat_t)
	if !ok {
		return nil, errors.New("the file's owner cannot be read")
	}
	if int(st.Uid) != os.Geteuid() {
		return nil, errors.New("owned by another user")
	}
	if fi.Mode().Perm()&0o077 != 0 {
		return nil, errors.New("reachable by group or others (mode must allow the owner only)")
	}
	if err := checkPrivateACL(f); err != nil {
		return nil, err
	}
	return io.ReadAll(io.LimitReader(f, maxPrivateRead))
}
