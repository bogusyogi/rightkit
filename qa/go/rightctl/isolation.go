package rightctl

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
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

// binding is one scratch root as a launch found it: the folder itself and a file
// with a random name in it, so that neither another folder under the same name
// nor a folder that got the old one's number passes for it at the close.
type binding struct {
	root, mark string
	folder     fs.FileInfo
}

// ownFolder is the real folder at path. Every folder above it is asked first, from
// the top: once one is known to be no link, the next name can lead nowhere else.
// So nothing outside the path as written is ever asked about. The caller has
// compared that path with the owner's.
func ownFolder(path string) (fs.FileInfo, error) {
	top := filepath.VolumeName(path) + string(filepath.Separator)
	at := top
	var info fs.FileInfo
	for _, name := range strings.Split(strings.TrimPrefix(path, top), string(filepath.Separator)) {
		at = filepath.Join(at, name)
		var err error
		if info, err = os.Lstat(at); err != nil {
			return nil, errors.New("a scratch root is not an existing folder")
		}
		// A Windows junction is irregular, not a link.
		if !info.IsDir() || info.Mode()&(os.ModeSymlink|os.ModeIrregular) != 0 {
			return nil, errors.New("a scratch root is a link, is under one or is not a folder")
		}
	}
	return info, nil
}

// scratch is root spelled without the Mac's own links, once its text alone shows
// that it is plain and apart from every owner root.
func (i *Isolation) scratch(root string) (string, error) {
	if i == nil || len(i.OwnerRoots) == 0 || len(i.ScratchRoots) == 0 {
		return "", errors.New("no owner and scratch roots to compare")
	}
	folded, err := ownerpath.Plain(root)
	if err != nil {
		return "", errors.New("a scratch root is not a plain absolute path")
	}
	owners := make([]string, 0, len(i.OwnerRoots))
	for _, owner := range i.OwnerRoots {
		plain, err := ownerpath.Plain(owner)
		if err != nil {
			return "", err
		}
		owners = append(owners, plain)
	}
	if ownerpath.Overlaps(folded, owners) {
		return "", errors.New("the tester and owner data roots overlap")
	}
	return ownerpath.Real(root), nil
}

// bind proves that every scratch root is an existing private folder apart from
// every owner root, and marks it. All roots are judged as text before the disk is
// asked about any. Only scratch roots and the folders above them are asked about.
func (i *Isolation) bind() ([]binding, error) {
	var roots []string
	if i != nil {
		roots = i.ScratchRoots
	}
	if len(roots) == 0 {
		return nil, errors.New("no owner and scratch roots to compare")
	}
	bound := make([]binding, 0, len(roots))
	for _, root := range roots {
		real, err := i.scratch(root)
		if err != nil {
			return nil, err
		}
		bound = append(bound, binding{root: real})
	}
	for n := range bound {
		b := &bound[n]
		var err error
		if b.folder, err = ownFolder(b.root); err != nil {
			return nil, err
		}
		var id [16]byte
		if _, err := rand.Read(id[:]); err != nil {
			return nil, err
		}
		b.mark = ".rightctl-" + hex.EncodeToString(id[:])
		mark, err := os.OpenFile(filepath.Join(b.root, b.mark), os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o600)
		if err != nil {
			return nil, errors.New("the tester's private folder cannot be marked")
		}
		if err := mark.Close(); err != nil {
			return nil, errors.New("the tester's private folder cannot be marked")
		}
	}
	return bound, nil
}

// same reports whether every folder is still the one that bind marked.
func same(bound []binding) bool {
	for _, b := range bound {
		now, err := ownFolder(b.root)
		if err != nil || !os.SameFile(b.folder, now) {
			return false
		}
		if mark, err := os.Lstat(filepath.Join(b.root, b.mark)); err != nil || !mark.Mode().IsRegular() {
			return false
		}
	}
	return len(bound) > 0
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
	if !ok || r.Restore.Mode != "isolated" || r.Restore.Required == nil || *r.Restore.Required || r.Restore.Verified != nil || len(s.bound) == 0 {
		return errors.New("isolation was not independently verified")
	}
	if !same(s.bound) {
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
	root, err := ownerpath.Plain(c.SuiteRoot)
	if err != nil {
		return errors.New("the suite folder must be a dedicated absolute directory")
	}
	user, err := daemon.PerUserDefault()
	if err != nil {
		return errors.New("cannot establish the default suite folder")
	}
	normal, err := ownerpath.Plain(filepath.Clean(user.Root()))
	if err != nil || root == normal {
		return errors.New("cannot establish a distinct private suite folder")
	}
	if c.Isolation == nil {
		return errors.New("a private suite folder needs Isolation")
	}
	inside := false
	for _, dir := range c.Isolation.ScratchRoots {
		real, err := c.Isolation.scratch(dir)
		if err != nil {
			return err
		}
		scratch := ownerpath.Fold(real)
		inside = inside || root == scratch || strings.HasPrefix(root, scratch+string(filepath.Separator))
	}
	if !inside {
		return errors.New("the private suite folder must be inside a verified scratch root")
	}
	if _, err := ownFolder(ownerpath.Real(c.SuiteRoot)); err != nil {
		return errors.New("the private suite folder must already exist, and be no link")
	}
	return nil
}
