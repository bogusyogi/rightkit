package rightctl

import (
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"

	"github.com/bogusyogi/rightkit/qa/go/daemon"
	"github.com/bogusyogi/rightkit/qa/go/internal/jsondoc"
	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
)

// Isolation lists the real data roots and the verified scratch roots of an
// isolated tester. The caller first proves which identity the tester uses.
// State is compared locally. Neither contents nor paths enter the report.
type Isolation struct {
	OwnerRoots   []string
	ScratchRoots []string
}

func resolvedRoot(path string) (string, error) {
	if !filepath.IsAbs(path) || filepath.Dir(path) == path {
		return "", errors.New("a data root is not a dedicated absolute path")
	}
	path = filepath.Clean(path)
	if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSymlink != 0 {
		return "", errors.New("a data root is an alias")
	} else if err != nil && !os.IsNotExist(err) {
		return "", errors.New("cannot resolve data root")
	}
	var rest []string
	for {
		if _, err := os.Lstat(path); os.IsNotExist(err) {
			parent := filepath.Dir(path)
			if parent == path {
				return "", errors.New("cannot resolve data root")
			}
			rest = append([]string{filepath.Base(path)}, rest...)
			path = parent
			continue
		}
		base, err := filepath.EvalSymlinks(path)
		if err != nil {
			return "", errors.New("cannot resolve data root")
		}
		full := filepath.Join(append([]string{base}, rest...)...)
		if runtime.GOOS == "darwin" || runtime.GOOS == "windows" {
			full = strings.ToLower(full)
		}
		return full, nil
	}
}

// sameState checks identity as well as metadata; equal bytes alone cannot
// establish that the file we opened is still the entry we intended to read.
func sameState(a, b fs.FileInfo) bool {
	return os.SameFile(a, b) && a.Mode() == b.Mode() && a.Size() == b.Size() && a.ModTime() == b.ModTime()
}

func observeRegular(path string, before fs.FileInfo, hash io.Writer) error {
	// Nonblocking open prevents a file replaced with a FIFO from hanging the
	// observer. Check the opened handle before reading any data.
	f, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NONBLOCK, 0)
	if err != nil {
		return err
	}
	defer f.Close()
	opened, err := f.Stat()
	if err != nil || !opened.Mode().IsRegular() || !sameState(before, opened) {
		return errors.New("owner entry changed")
	}
	h := sha256.New()
	n, err := io.Copy(h, f)
	if err != nil || n != before.Size() {
		return errors.New("owner entry changed")
	}
	finished, err := f.Stat()
	if err != nil || !sameState(before, finished) {
		return errors.New("owner entry changed")
	}
	current, err := os.Lstat(path)
	if err != nil || !sameState(before, current) {
		return errors.New("owner entry changed")
	}
	if err := f.Close(); err != nil {
		return err
	}
	_, err = hash.Write(h.Sum(nil))
	return err
}

func (i *Isolation) observe() ([32]byte, error) {
	var sum [32]byte
	if i == nil || len(i.OwnerRoots) == 0 || len(i.ScratchRoots) == 0 {
		return sum, errors.New("no owner and scratch roots to compare")
	}
	hash := sha256.New()
	for _, root := range i.OwnerRoots {
		owner, err := resolvedRoot(root)
		if err != nil {
			return sum, err
		}
		for _, other := range i.ScratchRoots {
			scratch, err := resolvedRoot(other)
			if err != nil {
				return sum, err
			}
			sep := string(filepath.Separator)
			if strings.HasPrefix(owner+sep, scratch+sep) || strings.HasPrefix(scratch+sep, owner+sep) {
				return sum, errors.New("the tester and owner data roots overlap")
			}
			fmt.Fprintf(hash, "scratch %q\n", scratch)
		}
		fmt.Fprintf(hash, "owner %q\n", owner)
		if _, err := os.Lstat(root); os.IsNotExist(err) {
			fmt.Fprintln(hash, "absent")
			continue
		}
		var dirs []struct {
			path string
			info fs.FileInfo
		}
		err = filepath.WalkDir(root, func(path string, _ fs.DirEntry, err error) error {
			if err != nil {
				return err
			}
			// Not d.Info(): on Windows the walk reads a folder's size as 0 and its time late, so it would not match below.
			info, err := os.Lstat(path)
			if err != nil {
				return err
			}
			if info.Mode()&os.ModeSocket != 0 {
				// Socket contents are not file data. Never open the endpoint.
				fmt.Fprintf(hash, "%q socket\n", path)
				return nil
			}
			fmt.Fprintf(hash, "%q %d %d %d\n", path, info.Mode(), info.Size(), info.ModTime().UnixNano())
			if info.IsDir() {
				dirs = append(dirs, struct {
					path string
					info fs.FileInfo
				}{path, info})
				return nil
			}
			if info.Mode()&os.ModeSymlink != 0 {
				target, err := os.Readlink(path)
				if err != nil {
					return err
				}
				current, err := os.Lstat(path)
				if err != nil || !sameState(info, current) {
					return errors.New("owner entry changed")
				}
				fmt.Fprintf(hash, "link %q\n", target)
				return nil
			}
			if !info.Mode().IsRegular() {
				return errors.New("unexpected entry in owner data")
			}
			return observeRegular(path, info, hash)
		})
		if err == nil {
			for _, dir := range dirs {
				current, statErr := os.Lstat(dir.path)
				if statErr != nil || !sameState(dir.info, current) {
					err = errors.New("owner directory changed")
					break
				}
			}
		}
		if err != nil {
			return sum, errors.New("owner data could not be compared")
		}
	}
	copy(sum[:], hash.Sum(nil))
	return sum, nil
}

type closeReport struct {
	Closed         bool `json:"closed"`
	HelpersStopped bool `json:"helpers_stopped"`
	Helpers        int  `json:"helpers"`
	Restore        struct {
		Verified *bool  `json:"verified"`
		Mode     string `json:"mode"`
		Pending  *bool  `json:"pending"`
		Required *bool  `json:"restore_required"`
	} `json:"restore"`
}

func terminal(report []byte) (closeReport, bool) {
	var r closeReport
	ok := jsondoc.Check(report) == nil && json.Unmarshal(report, &r) == nil && r.Closed && r.HelpersStopped && r.Restore.Pending != nil && !*r.Restore.Pending
	return r, ok
}

func restored(report []byte) bool {
	r, ok := terminal(report)
	return ok && r.Restore.Mode == "snapshot" && r.Restore.Verified != nil && *r.Restore.Verified && r.Restore.Required != nil && *r.Restore.Required
}

func (s *Session) verifyClose(report []byte) error {
	r, ok := terminal(report)
	if ok {
		s.closeState, s.helpers = observation.Closed, r.Helpers
	}
	if s.config.Isolation == nil {
		if !restored(report) {
			return errors.New("NOT RESTORED: no verified terminal snapshot")
		}
		s.restoreState = observation.Verified
		return nil
	}
	if !ok || r.Restore.Mode != "isolated" || r.Restore.Required == nil || *r.Restore.Required || r.Restore.Verified != nil || !s.observed {
		return errors.New("isolation was not independently verified")
	}
	after, err := s.config.Isolation.observe()
	if err != nil || after != s.before {
		return errors.New("owner data changed or its comparison failed")
	}
	s.restoreState = observation.Unchanged
	return nil
}

// profile is the kind of data a session has. Not its folder, not even hashed: a path can hold the user's name, and be guessed.
func (c Config) profile() string {
	if c.Isolation == nil {
		return "snapshot"
	}
	return "isolated"
}

// Never let an isolated session silently use the per-user control folder.
func (c Config) checkSuiteRoot() error {
	if c.SuiteRoot == "" {
		if c.Isolation != nil {
			return errors.New("an isolated tester needs a private suite folder")
		}
		return nil
	}
	root, err := resolvedRoot(c.SuiteRoot)
	if err != nil || filepath.Clean(c.SuiteRoot) != c.SuiteRoot {
		return errors.New("the suite folder must be a dedicated absolute directory")
	}
	info, err := os.Lstat(c.SuiteRoot)
	if err != nil || !info.IsDir() {
		return errors.New("the private suite folder must already exist")
	}
	user, err := daemon.PerUserDefault()
	if err != nil {
		return errors.New("cannot establish the default suite folder")
	}
	normal, err := resolvedRoot(user.Root())
	if err != nil || root == normal {
		return errors.New("cannot establish a distinct private suite folder")
	}
	if c.Isolation == nil {
		return nil
	}
	for _, dir := range c.Isolation.ScratchRoots {
		scratch, err := resolvedRoot(dir)
		if err == nil && (root == scratch || strings.HasPrefix(root, scratch+string(filepath.Separator))) {
			return nil
		}
	}
	return errors.New("the private suite folder must be inside a verified scratch root")
}
