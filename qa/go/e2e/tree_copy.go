package e2e

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"os/user"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"
	"testing"
	"time"
)

func IsFile(path string) bool {
	info, err := os.Stat(path)
	return err == nil && info.Mode().IsRegular()
}

func IsDir(path string) bool {
	info, err := os.Stat(path)
	return err == nil && info.IsDir()
}

func PathExists(path string) bool {
	_, err := os.Stat(path)
	return err == nil
}

func TempDir(t testing.TB, prefix string) (string, error) {
	dir, err := os.MkdirTemp("", prefix+"*")
	if err != nil {
		return "", err
	}
	t.Cleanup(func() { _ = os.RemoveAll(dir) })
	return dir, nil
}

type CopyOptions struct {
	NoOverwrite  bool
	KeepSymlinks bool
}

func NewCopyOptions(noOverwrite, keepSymlinks bool) CopyOptions {
	return CopyOptions{NoOverwrite: noOverwrite, KeepSymlinks: keepSymlinks}
}

func errAlreadyExists(path string) error {
	return &fs.PathError{Op: "copy_tree", Path: path, Err: fs.ErrExist}
}

func PathStartsWith(path, base string) bool {
	rel, err := filepath.Rel(filepath.Clean(base), filepath.Clean(path))
	if err != nil {
		return false
	}
	return rel == "." || (rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator)))
}

func resolvedPath(abs string) string {
	rest := ""
	at := abs
	for {
		if real, err := filepath.EvalSymlinks(at); err == nil {
			if rest == "" {
				return real
			}
			return filepath.Join(real, rest)
		}
		parent := filepath.Dir(at)
		if parent == at {
			return abs
		}
		if rest == "" {
			rest = filepath.Base(at)
		} else {
			rest = filepath.Join(filepath.Base(at), rest)
		}
		at = parent
	}
}

func CopyTree(src, dst string, options CopyOptions) error {
	inside := &fs.PathError{Op: "copy_tree", Path: dst, Err: errors.New("the destination is inside the source tree")}
	if PathStartsWith(dst, src) {
		return inside
	}
	info, err := os.Lstat(src)
	if err != nil {
		return err
	}
	if info.IsDir() {
		absSrc, err := filepath.Abs(src)
		if err != nil {
			return err
		}
		absDst, err := filepath.Abs(dst)
		if err != nil {
			return err
		}
		if PathStartsWith(resolvedPath(absDst), resolvedPath(absSrc)) {
			return inside
		}
	}
	return copyEntry(src, dst, options)
}

func copyEntry(src, dst string, options CopyOptions) error {
	info, err := os.Lstat(src)
	if err != nil {
		return err
	}
	switch {
	case info.Mode()&fs.ModeSymlink != 0:
		if options.KeepSymlinks {
			return copyLink(src, dst, options.NoOverwrite)
		}
		followed, err := os.Stat(src)
		if err != nil {
			return err
		}
		if followed.IsDir() {
			return &fs.PathError{Op: "copy_tree", Path: src, Err: errors.New("a symlink to a directory is not followed by copy_tree")}
		}
		return copyFile(src, dst, options.NoOverwrite, followed)
	case info.IsDir():
		return copyDir(src, dst, options, info)
	case info.Mode().IsRegular():
		return copyFile(src, dst, options.NoOverwrite, info)
	}
	return &fs.PathError{Op: "copy_tree", Path: src, Err: errors.New("not a file")}
}

func copyDir(src, dst string, options CopyOptions, info fs.FileInfo) error {
	if err := os.Mkdir(dst, 0o777); err != nil {
		if !errors.Is(err, fs.ErrExist) {
			return err
		}
		if options.NoOverwrite {
			return errAlreadyExists(dst)
		}
		existing, statErr := os.Lstat(dst)
		if statErr != nil {
			return statErr
		}
		if !existing.IsDir() {
			return &fs.PathError{Op: "copy_tree", Path: dst, Err: errors.New("not a directory")}
		}
	}
	entries, err := os.ReadDir(src)
	if err != nil {
		return err
	}
	for _, entry := range entries {
		if err := copyEntry(filepath.Join(src, entry.Name()), filepath.Join(dst, entry.Name()), options); err != nil {
			return err
		}
	}
	if runtime.GOOS != "windows" {
		return os.Chmod(dst, info.Mode().Perm())
	}
	return nil
}

func copyLink(src, dst string, noOverwrite bool) error {
	target, err := os.Readlink(src)
	if err != nil {
		return err
	}
	if _, err := os.Lstat(dst); err == nil {
		if noOverwrite {
			return errAlreadyExists(dst)
		}
		if err := os.Remove(dst); err != nil {
			return err
		}
	}
	return os.Symlink(target, dst)
}

func copyFile(src, dst string, noOverwrite bool, info fs.FileInfo) error {
	if _, err := os.Lstat(dst); err == nil && noOverwrite {
		return errAlreadyExists(dst)
	}
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()
	tmp, err := os.CreateTemp(filepath.Dir(dst), "."+filepath.Base(dst)+".tmp")
	if err != nil {
		return err
	}
	tmpName := tmp.Name()
	_, copyErr := io.Copy(tmp, in)
	closeErr := tmp.Close()
	if copyErr == nil {
		copyErr = closeErr
	}
	if copyErr == nil && runtime.GOOS != "windows" {
		copyErr = os.Chmod(tmpName, info.Mode().Perm())
	}
	if copyErr == nil {
		copyErr = os.Chtimes(tmpName, info.ModTime(), info.ModTime())
	}
	if copyErr == nil && noOverwrite {
		if _, err := os.Lstat(dst); err == nil {
			copyErr = errAlreadyExists(dst)
		}
	}
	if copyErr == nil {
		copyErr = os.Rename(tmpName, dst)
	}
	if copyErr != nil {
		_ = os.Remove(tmpName)
	}
	return copyErr
}

type RemoveReport struct {
	Removed  int
	Retained int
}

func RemoveTree(path string) (RemoveReport, error) {
	var report RemoveReport
	info, err := os.Lstat(path)
	if errors.Is(err, fs.ErrNotExist) {
		return report, nil
	}
	if err != nil {
		return report, err
	}
	if info.Mode()&fs.ModeSymlink != 0 {
		return report, &fs.PathError{Op: "remove_tree", Path: path, Err: errors.New("is a symlink")}
	}
	removeEntry(path, info, &report)
	return report, nil
}

func removeEntry(path string, info fs.FileInfo, report *RemoveReport) {
	if info.IsDir() && info.Mode()&fs.ModeSymlink == 0 {
		entries, err := os.ReadDir(path)
		if err != nil {
			report.Retained++
			return
		}
		for _, entry := range entries {
			child := filepath.Join(path, entry.Name())
			childInfo, err := os.Lstat(child)
			if err != nil {
				if !errors.Is(err, fs.ErrNotExist) {
					report.Retained++
				}
				continue
			}
			removeEntry(child, childInfo, report)
		}
	}
	if err := removeRetrying(path); err != nil {
		report.Retained++
		return
	}
	report.Removed++
}

func removeRetrying(path string) error {
	var err error
	for attempt := 0; attempt < 10; attempt++ {
		err = os.Remove(path)
		if err == nil || errors.Is(err, fs.ErrNotExist) {
			return nil
		}
		if runtime.GOOS != "windows" || !isSharingViolation(err) {
			return err
		}
		time.Sleep(time.Duration(attempt+1) * 20 * time.Millisecond)
	}
	return err
}

func isSharingViolation(err error) bool {
	var errno syscall.Errno
	if !errors.As(err, &errno) {
		return false
	}
	return errno == 5 || errno == 32 || errno == 33
}

func PublishFile(from, to string) error {
	f, err := os.OpenFile(from, os.O_RDWR, 0)
	if err != nil {
		return err
	}
	syncErr := f.Sync()
	closeErr := f.Close()
	if syncErr != nil {
		return syncErr
	}
	if closeErr != nil {
		return closeErr
	}
	if err := os.Rename(from, to); err != nil {
		return err
	}
	if runtime.GOOS != "windows" {
		for _, dir := range uniqueStrings(filepath.Dir(from), filepath.Dir(to)) {
			if d, err := os.Open(dir); err == nil {
				syncErr := d.Sync()
				_ = d.Close()
				if syncErr != nil {
					return syncErr
				}
			}
		}
	}
	return nil
}

func uniqueStrings(items ...string) []string {
	var out []string
	for _, s := range items {
		dup := false
		for _, o := range out {
			if o == s {
				dup = true
			}
		}
		if !dup {
			out = append(out, s)
		}
	}
	return out
}

func RenameExclusive(from, to string) error {
	if _, err := os.Lstat(to); err == nil {
		return &fs.PathError{Op: "rename_exclusive", Path: to, Err: fs.ErrExist}
	} else if !errors.Is(err, fs.ErrNotExist) {
		return err
	}
	return os.Rename(from, to)
}

type VerifiedCopy struct {
	SHA256 string
	Bytes  uint64
}

func CopyVerified(src, dest, expected string) (VerifiedCopy, error) {
	in, err := os.Open(src)
	if err != nil {
		return VerifiedCopy{}, err
	}
	defer in.Close()
	before, err := in.Stat()
	if err != nil {
		return VerifiedCopy{}, err
	}
	tmp, err := os.CreateTemp(filepath.Dir(dest), "."+filepath.Base(dest)+".tmp")
	if err != nil {
		return VerifiedCopy{}, err
	}
	tmpName := tmp.Name()
	cleanup := func(err error) (VerifiedCopy, error) {
		_ = tmp.Close()
		_ = os.Remove(tmpName)
		return VerifiedCopy{}, err
	}
	hasher := sha256.New()
	n, err := io.Copy(io.MultiWriter(tmp, hasher), in)
	if err != nil {
		return cleanup(err)
	}
	digest := hex.EncodeToString(hasher.Sum(nil))
	if n != before.Size() {
		return cleanup(fmt.Errorf("%s changed length while it was copied (%d, then %d)", src, before.Size(), n))
	}
	if expected != "" && !strings.EqualFold(expected, digest) {
		return cleanup(fmt.Errorf("digest mismatch for %s: expected %s, found %s", src, expected, digest))
	}
	if err := tmp.Sync(); err != nil {
		return cleanup(err)
	}
	if err := tmp.Close(); err != nil {
		_ = os.Remove(tmpName)
		return VerifiedCopy{}, err
	}
	again, err := SHA256File(tmpName)
	if err != nil || again != digest {
		_ = os.Remove(tmpName)
		if err == nil {
			err = fmt.Errorf("the copy of %s does not match its source", src)
		}
		return VerifiedCopy{}, err
	}
	if runtime.GOOS != "windows" {
		if err := os.Chmod(tmpName, 0o644); err != nil {
			_ = os.Remove(tmpName)
			return VerifiedCopy{}, err
		}
	}
	if err := PublishFile(tmpName, dest); err != nil {
		_ = os.Remove(tmpName)
		return VerifiedCopy{}, err
	}
	return VerifiedCopy{SHA256: digest, Bytes: uint64(n)}, nil
}

func SHA256File(path string) (string, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer f.Close()
	hasher := sha256.New()
	if _, err := io.Copy(hasher, f); err != nil {
		return "", err
	}
	return hex.EncodeToString(hasher.Sum(nil)), nil
}

func MigrateDir(from, to string) error {
	info, err := os.Lstat(from)
	if err != nil {
		return err
	}
	if info.Mode()&fs.ModeSymlink != 0 {
		return &fs.PathError{Op: "migrate_dir", Path: from, Err: errors.New("is a symlink")}
	}
	if !info.IsDir() {
		return &fs.PathError{Op: "migrate_dir", Path: from, Err: errors.New("not a directory")}
	}
	absFrom, err := filepath.Abs(from)
	if err != nil {
		return err
	}
	absTo, err := filepath.Abs(to)
	if err != nil {
		return err
	}
	if PathStartsWith(absTo, absFrom) {
		return &fs.PathError{Op: "migrate_dir", Path: to, Err: errors.New("the destination is inside the source")}
	}
	if err := os.MkdirAll(filepath.Dir(absTo), 0o777); err != nil {
		return err
	}
	if err := os.Rename(absFrom, absTo); err == nil {
		return nil
	}
	if err := CopyTree(absFrom, absTo, NewCopyOptions(true, true)); err != nil {
		return err
	}
	return os.RemoveAll(absFrom)
}

func AccountHome() (string, error) {
	u, err := user.Current()
	if err != nil {
		return "", err
	}
	if u.HomeDir == "" || !filepath.IsAbs(u.HomeDir) {
		return "", fmt.Errorf("the account home of %s is unavailable or not absolute", u.Username)
	}
	return u.HomeDir, nil
}
