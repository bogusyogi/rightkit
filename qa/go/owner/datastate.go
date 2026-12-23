package owner

// What the owner's data holds, so a journey that must not touch it can show that it did not.

import (
	"errors"
	"io/fs"
	"os"
)

// DataState is every entry of the folders `[snapshot]` covers, read the way the snapshot reads them.
type DataState struct{ roots []dataState }

type dataState struct {
	path    string
	existed bool
	entries []snapEntry
}

// ReadDataState reads every folder `[snapshot]` covers. It changes nothing. Compare two reads with Changed, while the
// app that owns the data is not running.
func (c QaConfig) ReadDataState() (DataState, error) {
	cfg, err := c.RequireSnapshot()
	if err != nil {
		return DataState{}, err
	}
	env := defaultSnapEnv()
	roots, err := resolveSnapRoots(env, cfg, snapManagedRoot())
	if err != nil {
		return DataState{}, err
	}
	excludes, err := resolveSnapExcludes(env, cfg, roots)
	if err != nil {
		return DataState{}, err
	}
	if len(roots) == 0 {
		return DataState{}, errf("[snapshot] covers no folder, so nothing would be compared")
	}
	var state DataState
	for i, root := range roots {
		read := dataState{path: root.path, existed: true}
		_, err := os.Lstat(root.path)
		switch {
		case errors.Is(err, fs.ErrNotExist):
			read.existed = false
		case err != nil:
			return DataState{}, errf("cannot stat %s: %v", root.path, err)
		case root.file:
			entry, err := snapFileEntry(root.path)
			if err != nil {
				return DataState{}, err
			}
			read.entries = []snapEntry{entry}
		default:
			if read.entries, err = snapScan(root.path, excludes[i]); err != nil {
				return DataState{}, err
			}
		}
		state.roots = append(state.roots, read)
	}
	return state, nil
}

// Changed is what differs from s to after, one line each; empty when nothing does.
func (s DataState) Changed(after DataState) []string {
	if len(s.roots) != len(after.roots) {
		return []string{"the set of folders [snapshot] covers changed"}
	}
	var changed []string
	for i, before := range s.roots {
		now := after.roots[i]
		if before.path != now.path || before.existed != now.existed {
			changed = append(changed, before.path+": it appeared, vanished or moved")
			continue
		}
		for _, difference := range snapDiff(before.entries, now.entries, true) {
			changed = append(changed, before.path+": "+difference)
		}
	}
	return changed
}
