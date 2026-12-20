package owner

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"unicode/utf8"
)

// snapEntry is snapshot.rs Entry: one path under a root (`/`-separated), its kind and content.
type snapEntry struct {
	Rel    string  `json:"rel"`
	Kind   string  `json:"kind"`
	Size   uint64  `json:"size"`
	Sha256 *string `json:"sha256"`
	Target *string `json:"target"`
	Mode   *uint32 `json:"mode"`
}

func snapKindOf(fi os.FileInfo) string {
	m := fi.Mode()
	switch {
	case m&os.ModeSymlink != 0:
		return "symlink"
	case m.IsDir():
		return "dir"
	case m.IsRegular():
		return "file"
	}
	return "other"
}

func snapModePtr(fi os.FileInfo) *uint32 {
	if bits, ok := snapModeOf(fi); ok {
		return &bits
	}
	return nil
}

func sha256File(path string) (string, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return "", err
	}
	return hex.EncodeToString(h.Sum(nil)), nil
}

func snapRelPath(root, rel string) string { return filepath.Join(root, filepath.FromSlash(rel)) }

func snapExcluded(rel string, exclude []string) bool {
	for _, e := range exclude {
		if rel == e || strings.HasPrefix(rel, e+"/") {
			return true
		}
	}
	return false
}

// snapScan is scan_excluding: every entry under root without the excluded paths, sorted by rel (a
// parent always sorts before its children). Never follows a symlink.
func snapScan(root string, exclude []string) ([]snapEntry, error) {
	out := []snapEntry{}
	if err := snapScanDir(root, "", exclude, &out); err != nil {
		return nil, err
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Rel < out[j].Rel })
	return out, nil
}

func snapScanDir(dir, prefix string, exclude []string, out *[]snapEntry) error {
	items, err := os.ReadDir(dir)
	if err != nil {
		return errf("cannot read %s: %v", dir, err)
	}
	for _, item := range items {
		name := item.Name()
		path := filepath.Join(dir, name)
		if !utf8.ValidString(name) {
			return errf("%s has a name that is not valid UTF-8", path)
		}
		rel := name
		if prefix != "" {
			rel = prefix + "/" + name
		}
		if snapExcluded(rel, exclude) {
			continue
		}
		fi, err := os.Lstat(path)
		if err != nil {
			return errf("cannot stat %s: %v", path, err)
		}
		if err := snapRefuseReparse(path, fi); err != nil {
			return err
		}
		switch kind := snapKindOf(fi); kind {
		case "symlink":
			target, err := os.Readlink(path)
			if err != nil {
				return errf("cannot read link %s: %v", path, err)
			}
			if !utf8.ValidString(target) {
				return errf("%s is not valid UTF-8", target)
			}
			*out = append(*out, snapEntry{Rel: rel, Kind: kind, Target: &target})
		case "dir":
			*out = append(*out, snapEntry{Rel: rel, Kind: kind, Mode: snapModePtr(fi)})
			if err := snapScanDir(path, rel, exclude, out); err != nil {
				return err
			}
		case "file":
			sha, err := sha256File(path)
			if err != nil {
				return errf("cannot hash %s: %v", path, err)
			}
			*out = append(*out, snapEntry{Rel: rel, Kind: kind, Size: uint64(fi.Size()), Sha256: &sha, Mode: snapModePtr(fi)})
		default:
			*out = append(*out, snapEntry{Rel: rel, Kind: kind})
		}
	}
	return nil
}

func eqStrPtr(a, b *string) bool {
	if a == nil || b == nil {
		return a == b
	}
	return *a == *b
}

func eqModePtr(a, b *uint32) bool {
	if a == nil || b == nil {
		return a == b
	}
	return *a == *b
}

// snapDiff is diff: the differences between expected and actual (at most 20 lines). `other`
// entries are ignored on both sides. Modes are compared only when modes is set.
func snapDiff(expected, actual []snapEntry, modes bool) []string {
	index := func(v []snapEntry) (map[string]snapEntry, []string) {
		m := map[string]snapEntry{}
		var keys []string
		for _, e := range v {
			if e.Kind != "other" {
				m[e.Rel] = e
				keys = append(keys, e.Rel)
			}
		}
		sort.Strings(keys)
		return m, keys
	}
	ex, exKeys := index(expected)
	ac, acKeys := index(actual)
	var out []string
	for _, rel := range exKeys {
		e := ex[rel]
		a, ok := ac[rel]
		if !ok {
			out = append(out, "missing "+rel)
		} else if a.Kind != e.Kind || a.Size != e.Size || !eqStrPtr(a.Sha256, e.Sha256) || !eqStrPtr(a.Target, e.Target) || (modes && !eqModePtr(a.Mode, e.Mode)) {
			out = append(out, "differs "+rel)
		}
		if len(out) >= 20 {
			return out
		}
	}
	for _, rel := range acKeys {
		if _, ok := ex[rel]; !ok {
			out = append(out, "extra "+rel)
			if len(out) >= 20 {
				break
			}
		}
	}
	return out
}

// ---------------------------------------------------------------------------- removal and copy

func snapRemoveTree(path string) error {
	if os.RemoveAll(path) == nil {
		return nil
	}
	// A read-only file or folder (Windows) blocks the delete: clear the flags and retry once.
	var clearAll func(dir string)
	clearAll = func(dir string) {
		snapClearReadonly(dir)
		items, err := os.ReadDir(dir)
		if err != nil {
			return
		}
		for _, item := range items {
			p := filepath.Join(dir, item.Name())
			if fi, err := os.Lstat(p); err == nil && fi.IsDir() && fi.Mode()&os.ModeSymlink == 0 {
				clearAll(p)
			} else {
				snapClearReadonly(p)
			}
		}
	}
	clearAll(path)
	if err := os.RemoveAll(path); err != nil {
		return errf("cannot remove %s: %v", path, err)
	}
	return nil
}

func snapRemoveAny(path string, fi os.FileInfo) error {
	if fi.IsDir() && fi.Mode()&os.ModeSymlink == 0 {
		return snapRemoveTree(path)
	}
	snapClearReadonly(path)
	if err := os.Remove(path); err != nil {
		return errf("cannot remove %s: %v", path, err)
	}
	return nil
}

// snapCopyFile copies the content and permission bits of from to a new file at to, replacing a
// non-directory already there.
func snapCopyFile(from, to string) error {
	src, err := os.Open(from)
	if err != nil {
		return errf("cannot copy %s: %v", from, err)
	}
	defer src.Close()
	fi, err := src.Stat()
	if err != nil {
		return errf("cannot copy %s: %v", from, err)
	}
	if old, err := os.Lstat(to); err == nil && !old.IsDir() {
		snapClearReadonly(to)
		_ = os.Remove(to)
	}
	dst, err := os.OpenFile(to, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, fi.Mode().Perm()|0o200)
	if err != nil {
		return errf("cannot copy %s: %v", from, err)
	}
	if _, err := io.Copy(dst, src); err != nil {
		_ = dst.Close()
		return errf("cannot copy %s: %v", from, err)
	}
	if err := dst.Close(); err != nil {
		return errf("cannot copy %s: %v", from, err)
	}
	if fi.Mode().Perm()&0o200 == 0 {
		if err := os.Chmod(to, fi.Mode().Perm()); err != nil {
			return errf("cannot copy %s: %v", from, err)
		}
	}
	return nil
}

const snapStoreDir = "store"

// snapStoreKey is a store entry's name: the content's sha256, and its Unix mode where it has one
// (a hard link shares the mode).
func snapStoreKey(sha string, mode *uint32) string {
	if mode != nil {
		return fmt.Sprintf("%s-%o", sha, *mode)
	}
	return sha
}

func isHex64(s string) bool {
	if len(s) != 64 {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f' || c >= 'A' && c <= 'F') {
			return false
		}
	}
	return true
}

// snapStoreFile hard-links a file whose content the app's store already holds, and copies into the
// store only content it has not seen (SSOT 1.4 O3). The copy is hashed against the manifest after.
func snapStoreFile(store, from, key, to string) error {
	stored := filepath.Join(store, key)
	if fi, err := os.Stat(stored); err != nil || !fi.Mode().IsRegular() {
		if err := os.MkdirAll(store, 0o755); err != nil {
			return errf("cannot create %s: %v", store, err)
		}
		tmp := filepath.Join(store, fmt.Sprintf("%s.%d.tmp", key, os.Getpid()))
		if err := snapCopyFile(from, tmp); err != nil {
			return err
		}
		if err := os.Rename(tmp, stored); err != nil {
			return errf("cannot store %s: %v", stored, err)
		}
	}
	if err := os.Link(stored, to); err != nil {
		return snapCopyFile(stored, to)
	}
	return nil
}

// snapPruneStore drops every store entry the latest snapshot does not use.
func snapPruneStore(store string, keep map[string]bool) {
	items, err := os.ReadDir(store)
	if err != nil {
		return
	}
	for _, item := range items {
		if !keep[item.Name()] {
			p := filepath.Join(store, item.Name())
			snapClearReadonly(p)
			_ = os.Remove(p)
		}
	}
}

func snapCopyTree(src, dst string, entries []snapEntry, store string) error {
	if err := os.MkdirAll(dst, 0o755); err != nil {
		return errf("cannot create %s: %v", dst, err)
	}
	for _, e := range entries {
		from := snapRelPath(src, e.Rel)
		to := snapRelPath(dst, e.Rel)
		switch e.Kind {
		case "dir":
			if err := os.MkdirAll(to, 0o755); err != nil {
				return errf("cannot create %s: %v", to, err)
			}
		case "file":
			if store != "" && e.Sha256 != nil && isHex64(*e.Sha256) {
				if err := snapStoreFile(store, from, snapStoreKey(*e.Sha256, e.Mode), to); err != nil {
					return err
				}
			} else if err := snapCopyFile(from, to); err != nil {
				return err
			}
		case "symlink":
			target := ""
			if e.Target != nil {
				target = *e.Target
			}
			if err := snapMakeSymlink(target, to); err != nil {
				return errf("cannot create symlink %s: %v", to, err)
			}
		}
	}
	return nil
}

// ------------------------------------------------------------------------ restore of one root

func snapRestoreFile(from, to string) error {
	if fi, err := os.Lstat(to); err == nil {
		if fi.IsDir() || fi.Mode()&os.ModeSymlink != 0 {
			if err := snapRemoveAny(to, fi); err != nil {
				return err
			}
		} else {
			snapClearReadonly(to)
		}
	}
	tmp := filepath.Join(filepath.Dir(to), filepath.Base(to)+".rkqa-restore")
	if err := snapCopyFile(from, tmp); err != nil {
		return err
	}
	if err := os.Rename(tmp, to); err != nil {
		return errf("cannot put back %s: %v", to, err)
	}
	return nil
}

// snapPruneExtras deletes everything under dir that the manifest does not list (children before
// parents).
func snapPruneExtras(dir, prefix string, expected map[string]snapEntry, exclude []string) error {
	items, err := os.ReadDir(dir)
	if err != nil {
		return errf("cannot read %s: %v", dir, err)
	}
	for _, item := range items {
		path := filepath.Join(dir, item.Name())
		rel := item.Name()
		if prefix != "" {
			rel = prefix + "/" + rel
		}
		if snapExcluded(rel, exclude) {
			continue
		}
		fi, err := os.Lstat(path)
		if err != nil {
			return errf("cannot stat %s: %v", path, err)
		}
		e, listed := expected[rel]
		if !listed || e.Kind != snapKindOf(fi) {
			if err := snapRemoveAny(path, fi); err != nil {
				return err
			}
		} else if fi.IsDir() && fi.Mode()&os.ModeSymlink == 0 {
			if err := snapPruneExtras(path, rel, expected, exclude); err != nil {
				return err
			}
		}
	}
	return nil
}

func snapApplyModes(live string, entries []snapEntry) error {
	for i := len(entries) - 1; i >= 0; i-- {
		e := entries[i]
		if (e.Kind != "dir" && e.Kind != "file") || e.Mode == nil {
			continue
		}
		p := snapRelPath(live, e.Rel)
		fi, err := os.Lstat(p)
		if err != nil {
			return errf("cannot stat %s: %v", p, err)
		}
		if have, ok := snapModeOf(fi); ok && have != *e.Mode {
			if err := snapApplyMode(p, *e.Mode); err != nil {
				return errf("cannot set the mode of %s: %v", p, err)
			}
		}
	}
	return nil
}

// snapFileEntry is file_entry: the one entry of a file root, the file under its own name.
func snapFileEntry(path string) (snapEntry, error) {
	fi, err := os.Lstat(path)
	if err != nil {
		return snapEntry{}, errf("cannot stat %s: %v", path, err)
	}
	if err := snapRefuseReparse(path, fi); err != nil {
		return snapEntry{}, err
	}
	if !fi.Mode().IsRegular() {
		return snapEntry{}, errf("%s is not a plain file (a symbolic link or folder cannot be a file root); refusing it", path)
	}
	sha, err := sha256File(path)
	if err != nil {
		return snapEntry{}, errf("cannot hash %s: %v", path, err)
	}
	return snapEntry{Rel: filepath.Base(path), Kind: "file", Size: uint64(fi.Size()), Sha256: &sha, Mode: snapModePtr(fi)}, nil
}

func snapRestoreFileRoot(live, snapRoot string, existed bool, entries []snapEntry) error {
	if !existed {
		// The file did not exist when the snapshot was taken: whatever is there was made by the run.
		if fi, err := os.Lstat(live); err == nil {
			return snapRemoveAny(live, fi)
		}
		return nil
	}
	if len(entries) == 0 {
		return errf("the snapshot manifest holds no entry for a file root")
	}
	e := entries[0]
	from := snapRelPath(snapRoot, e.Rel)
	same := false
	if fi, err := os.Lstat(live); err == nil && fi.Mode().IsRegular() && uint64(fi.Size()) == e.Size {
		if sha, err := sha256File(live); err == nil && e.Sha256 != nil && sha == *e.Sha256 {
			same = true
		}
	}
	if !same {
		if err := os.MkdirAll(filepath.Dir(live), 0o755); err != nil {
			return errf("cannot create %s: %v", filepath.Dir(live), err)
		}
		if err := snapRestoreFile(from, live); err != nil {
			return err
		}
	}
	if e.Mode != nil {
		if err := snapApplyMode(live, *e.Mode); err != nil {
			return errf("cannot set the mode of %s: %v", live, err)
		}
	}
	after, err := snapFileEntry(live)
	if err != nil {
		return err
	}
	if problems := snapDiff(entries, []snapEntry{after}, true); len(problems) > 0 {
		return errf("%s does not match the snapshot after the restore: %s", live, strings.Join(problems, "; "))
	}
	return nil
}

// snapRestoreRoot puts one folder root back to the manifest exactly: content, kind, symlink
// targets, modes and nothing extra, then verifies it.
func snapRestoreRoot(live, snapRoot string, existed bool, entries []snapEntry, exclude []string) error {
	if !existed {
		// The folder did not exist when the snapshot was taken: whatever is there now was made
		// during the run.
		if fi, err := os.Lstat(live); err == nil {
			return snapRemoveAny(live, fi)
		}
		return nil
	}
	if fi, err := os.Lstat(live); err == nil {
		if !(fi.IsDir() && fi.Mode()&os.ModeSymlink == 0) {
			if err := snapRemoveAny(live, fi); err != nil {
				return err
			}
			if err := os.MkdirAll(live, 0o755); err != nil {
				return errf("cannot create %s: %v", live, err)
			}
		}
	} else if err := os.MkdirAll(live, 0o755); err != nil {
		return errf("cannot create %s: %v", live, err)
	}
	// A: put back everything that is missing or different (parents first).
	for _, e := range entries {
		to := snapRelPath(live, e.Rel)
		from := snapRelPath(snapRoot, e.Rel)
		fi, statErr := os.Lstat(to)
		have := statErr == nil
		switch e.Kind {
		case "dir":
			switch {
			case have && fi.IsDir() && fi.Mode()&os.ModeSymlink == 0:
			case have:
				if err := snapRemoveAny(to, fi); err != nil {
					return err
				}
				if err := os.Mkdir(to, 0o755); err != nil {
					return errf("cannot create %s: %v", to, err)
				}
			default:
				if err := os.MkdirAll(to, 0o755); err != nil {
					return errf("cannot create %s: %v", to, err)
				}
			}
		case "file":
			same := false
			if have && fi.Mode().IsRegular() && uint64(fi.Size()) == e.Size && e.Sha256 != nil {
				if sha, err := sha256File(to); err == nil && sha == *e.Sha256 {
					same = true
				}
			}
			if !same {
				if err := snapRestoreFile(from, to); err != nil {
					return err
				}
			}
		case "symlink":
			want := ""
			if e.Target != nil {
				want = *e.Target
			}
			same := false
			if have && fi.Mode()&os.ModeSymlink != 0 {
				if got, err := os.Readlink(to); err == nil && got == want {
					same = true
				}
			}
			if !same {
				if have {
					if err := snapRemoveAny(to, fi); err != nil {
						return err
					}
				}
				if err := snapMakeSymlink(want, to); err != nil {
					return errf("cannot create symlink %s: %v", to, err)
				}
			}
		}
	}
	// B: delete what the run added.
	expected := map[string]snapEntry{}
	for _, e := range entries {
		if e.Kind != "other" {
			expected[e.Rel] = e
		}
	}
	if err := snapPruneExtras(live, "", expected, exclude); err != nil {
		return err
	}
	// C: modes, then D: verify against the manifest.
	if err := snapApplyModes(live, entries); err != nil {
		return err
	}
	after, err := snapScan(live, exclude)
	if err != nil {
		return err
	}
	if problems := snapDiff(entries, after, true); len(problems) > 0 {
		return errf("%s does not match the snapshot after the restore: %s", live, strings.Join(problems, "; "))
	}
	return nil
}
