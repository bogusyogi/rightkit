package rightctl

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"

	"github.com/bogusyogi/rightkit/qa/go/daemon"
	"github.com/bogusyogi/rightkit/qa/go/internal/jsondoc"
	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
	"github.com/bogusyogi/rightkit/qa/go/internal/ownerpath"
)

// Isolation names the owner's data roots and the private scratch roots of an
// isolated tester. The caller first proves which identity the tester uses.
// An owner root is only text here: nothing opens, lists, resolves or asks the
// disk about it, so this cannot say whether the owner's data changed. It says
// that the tester's own roots are somewhere else. No path enters the report.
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

// separate proves that every scratch root is an existing private folder that no
// owner root holds or is held by. It returns what the scratch roots are, so that
// the close can tell whether one was replaced. Only scratch roots are read.
func (i *Isolation) separate() (string, error) {
	if i == nil || len(i.OwnerRoots) == 0 || len(i.ScratchRoots) == 0 {
		return "", errors.New("no owner and scratch roots to compare")
	}
	owners := make([]string, 0, len(i.OwnerRoots))
	for _, root := range i.OwnerRoots {
		owner, err := ownerpath.Plain(root)
		if err != nil {
			return "", err
		}
		owners = append(owners, owner)
	}
	var found strings.Builder
	for _, root := range i.ScratchRoots {
		// Before the disk is asked: a scratch root under an owner root is the owner's.
		if ownerpath.Overlaps(ownerpath.Fold(filepath.Clean(root)), owners) {
			return "", errors.New("the tester and owner data roots overlap")
		}
		scratch, err := resolvedRoot(root)
		if err != nil {
			return "", err
		}
		if info, err := os.Lstat(root); err != nil || !info.IsDir() {
			return "", errors.New("a scratch root is not an existing folder")
		}
		if ownerpath.Overlaps(ownerpath.Fold(scratch), owners) {
			return "", errors.New("the tester and owner data roots overlap")
		}
		fmt.Fprintf(&found, "%q\n", scratch)
	}
	return found.String(), nil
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
	if !ok || r.Restore.Mode != "isolated" || r.Restore.Required == nil || *r.Restore.Required || r.Restore.Verified != nil || s.scratch == "" {
		return errors.New("isolation was not independently verified")
	}
	after, err := s.config.Isolation.separate()
	if err != nil || after != s.scratch {
		return errors.New("the tester's private folder changed during the session")
	}
	s.restoreState = observation.Separate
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
	normal, err := ownerpath.Plain(filepath.Clean(user.Root()))
	if err != nil || ownerpath.Fold(root) == normal {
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
