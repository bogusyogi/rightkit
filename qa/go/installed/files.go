//go:build windows || linux || darwin

package installed

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"syscall"
)

// ArtifactFile is one file of an output folder.
type ArtifactFile struct {
	Path   string `json:"path"`
	Bytes  int64  `json:"bytes"`
	SHA256 string `json:"sha256"`
}

// Artifact is the evidence of an output: a file, or every file of a folder.
type Artifact struct {
	Path   string         `json:"path"`
	Kind   string         `json:"kind"`
	Bytes  int64          `json:"bytes,omitempty"`
	SHA256 string         `json:"sha256,omitempty"`
	Files  []ArtifactFile `json:"files,omitempty"`
}

func artifactFile(path, label string, info fs.FileInfo) (ArtifactFile, error) {
	if info.Size() <= 0 {
		return ArtifactFile{}, fmt.Errorf("%s: empty artifact file: %s", label, path)
	}
	hash, err := hashRegular(path)
	if err != nil {
		return ArtifactFile{}, fmt.Errorf("%s: %w", label, err)
	}
	return ArtifactFile{Path: path, Bytes: info.Size(), SHA256: hash}, nil
}

// ArtifactEvidence reads the size and SHA-256 of a file, or of every file under a
// folder. Empty files, empty folders, links and special files are refused.
func ArtifactEvidence(path, label string) (Artifact, error) {
	var none Artifact
	info, err := os.Lstat(path)
	if err != nil {
		return none, fmt.Errorf("%s: artifact missing: %w", label, err)
	}
	if info.Mode().IsRegular() {
		file, err := artifactFile(path, label, info)
		if err != nil {
			return none, err
		}
		return Artifact{Path: path, Kind: "file", Bytes: file.Bytes, SHA256: file.SHA256}, nil
	}
	if !info.IsDir() {
		return none, fmt.Errorf("%s: artifact is not file/dir: %s", label, path)
	}
	var files []ArtifactFile
	err = filepath.WalkDir(path, func(child string, entry fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if entry.IsDir() {
			return nil
		}
		info, err := os.Lstat(child)
		if err != nil {
			return err
		}
		if !info.Mode().IsRegular() {
			return fmt.Errorf("%s: artifact entry is not file/dir: %s", label, child)
		}
		file, err := artifactFile(child, label, info)
		if err != nil {
			return err
		}
		files = append(files, file)
		return nil
	})
	if err != nil {
		return none, err
	}
	if len(files) == 0 {
		return none, fmt.Errorf("%s: artifact directory has no files: %s", label, path)
	}
	return Artifact{Path: path, Kind: "directory", Files: files}, nil
}

// Entry is one thing in a snapshot.
type Entry struct {
	Directory bool   `json:"directory,omitempty"`
	Bytes     int64  `json:"bytes,omitempty"`
	SHA256    string `json:"sha256,omitempty"`
	Symlink   string `json:"symlink,omitempty"`
	Special   string `json:"special,omitempty"`
	Mode      uint32 `json:"mode,omitempty"`
	Locked    bool   `json:"locked,omitempty"`
}

// Snapshot is a private root as it was. Root is set when the root is not a
// folder; Entries are keyed by slash paths below a root folder.
type Snapshot struct {
	Exists  bool             `json:"exists"`
	Root    *Entry           `json:"root,omitempty"`
	Entries map[string]Entry `json:"entries,omitempty"`
}

// SnapshotOptions bounds a snapshot. The zero value is 100000 entries on this system.
type SnapshotOptions struct {
	MaxEntries int
	GOOS       string
	hash       func(string) (string, error)
}

func specialKind(mode fs.FileMode) string {
	switch {
	case mode&fs.ModeSocket != 0:
		return "socket"
	case mode&fs.ModeNamedPipe != 0:
		return "fifo"
	case mode&fs.ModeCharDevice != 0:
		return "char-device"
	case mode&fs.ModeDevice != 0:
		return "block-device"
	}
	return "other"
}

// sharingViolation is Windows' answer for a file another process holds.
func sharingViolation(err error) bool {
	var errno syscall.Errno
	return errors.As(err, &errno) && (errno == 32 || errno == 33)
}

func (o SnapshotOptions) entry(path string, info fs.FileInfo) (Entry, error) {
	switch mode := info.Mode(); {
	case mode.IsDir():
		return Entry{Directory: true}, nil
	case mode&fs.ModeSymlink != 0:
		target, err := os.Readlink(path)
		return Entry{Symlink: target}, err
	case mode.IsRegular():
		hash, err := o.hash(path)
		if err != nil {
			if o.GOOS == "windows" && info.Size() == 0 && sharingViolation(err) {
				return Entry{Locked: true}, nil
			}
			return Entry{}, err
		}
		return Entry{Bytes: info.Size(), SHA256: hash}, nil
	default:
		return Entry{Special: specialKind(mode), Mode: uint32(mode)}, nil
	}
}

// SnapshotTree records a private root: sizes and SHA-256 of files, folders,
// links, special files by kind, and an empty file Windows holds locked. It fails
// past the entry limit and on anything it cannot read.
func SnapshotTree(root string, o SnapshotOptions) (Snapshot, error) {
	if o.MaxEntries == 0 {
		o.MaxEntries = 100_000
	}
	if o.GOOS == "" {
		o.GOOS = runtime.GOOS
	}
	if o.hash == nil {
		o.hash = hashRegular
	}
	info, err := os.Lstat(root)
	if errors.Is(err, fs.ErrNotExist) {
		return Snapshot{}, nil
	}
	if err != nil {
		return Snapshot{}, err
	}
	if !info.IsDir() {
		entry, err := o.entry(root, info)
		if err != nil {
			return Snapshot{}, err
		}
		return Snapshot{Exists: true, Root: &entry}, nil
	}
	entries := map[string]Entry{}
	var visit func(dir, below string) error
	visit = func(dir, below string) error {
		listed, err := os.ReadDir(dir)
		if err != nil {
			return err
		}
		for _, item := range listed {
			if len(entries) >= o.MaxEntries {
				return fmt.Errorf("state snapshot exceeded entry bound: %s", root)
			}
			child := filepath.Join(dir, item.Name())
			key := item.Name()
			if below != "" {
				key = below + "/" + key
			}
			info, err := os.Lstat(child)
			if err != nil {
				return err
			}
			entry, err := o.entry(child, info)
			if err != nil {
				return err
			}
			entries[key] = entry
			if entry.Directory {
				if err := visit(child, key); err != nil {
					return err
				}
			}
		}
		return nil
	}
	if err := visit(root, ""); err != nil {
		return Snapshot{}, err
	}
	return Snapshot{Exists: true, Entries: entries}, nil
}

// SnapshotDiff lists how after differs from before; nothing means they match.
func SnapshotDiff(before, after Snapshot) []string {
	var out []string
	if before.Exists != after.Exists {
		out = append(out, fmt.Sprintf("root exists: %t, then %t", before.Exists, after.Exists))
	}
	if (before.Root == nil) != (after.Root == nil) || (before.Root != nil && *before.Root != *after.Root) {
		out = append(out, "root changed")
	}
	for key, was := range before.Entries {
		now, ok := after.Entries[key]
		if !ok {
			out = append(out, "removed "+key)
		} else if now != was {
			out = append(out, "changed "+key)
		}
	}
	for key := range after.Entries {
		if _, ok := before.Entries[key]; !ok {
			out = append(out, "added "+key)
		}
	}
	sort.Strings(out)
	return out
}

// SnapshotGuards snapshots every guarded root. No roots is an error, as the
// comparison could not fail.
func SnapshotGuards(roots []string) (map[string]Snapshot, error) {
	if len(roots) == 0 {
		return nil, errors.New("no private roots to guard")
	}
	out := map[string]Snapshot{}
	for _, root := range roots {
		snapshot, err := SnapshotTree(root, SnapshotOptions{})
		if err != nil {
			return nil, fmt.Errorf("guard %s: %w", root, err)
		}
		out[root] = snapshot
	}
	return out, nil
}

// GuardDiff lists how the guarded roots changed; nothing means they match.
func GuardDiff(before, after map[string]Snapshot) []string {
	var out []string
	if len(before) == 0 {
		out = append(out, "nothing was guarded")
	}
	for root, was := range before {
		now, ok := after[root]
		if !ok {
			out = append(out, root+": not read again")
			continue
		}
		for _, line := range SnapshotDiff(was, now) {
			out = append(out, root+": "+line)
		}
	}
	for root := range after {
		if _, ok := before[root]; !ok {
			out = append(out, root+": not read before")
		}
	}
	sort.Strings(out)
	return out
}
