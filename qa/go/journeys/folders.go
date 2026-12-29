package journeys

import (
	"maps"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"slices"
)

// FolderFaults compares the manifest with the journey folders under dir, a path in root with forward slashes such as
// "qa/go/journeys", and returns one line per fault: a runnable entry without a Go test under dir; a folder that no
// entry names, no suite imports and excused (folder to reason) does not list; an excused folder that an entry names or
// that does not exist. A suite is a suite_*_test.go in a folder an entry names; it runs the folders it imports.
func (m *Manifest) FolderFaults(root, dir string, excused map[string]string) ([]string, error) {
	var faults []string
	named := map[string]bool{}
	for _, j := range m.Journeys {
		switch {
		case j.Go != nil && path.Dir(j.Go.Dir) == dir:
			named[path.Base(j.Go.Dir)] = true
		case !j.Declared && len(j.Members) == 0:
			faults = append(faults, j.ID+" names no Go test under "+dir)
		}
	}

	folder := filepath.Join(root, filepath.FromSlash(dir))
	imported := regexp.MustCompile(`"[^"\n]*/` + regexp.QuoteMeta(path.Base(dir)) + `/([a-z0-9_]+)"`)
	run := map[string]bool{}
	for name := range named {
		suites, err := filepath.Glob(filepath.Join(folder, name, "suite_*_test.go"))
		if err != nil {
			return nil, err
		}
		for _, suite := range suites {
			source, err := os.ReadFile(suite)
			if err != nil {
				return nil, err
			}
			for _, found := range imported.FindAllSubmatch(source, -1) {
				run[string(found[1])] = true
			}
		}
	}

	entries, err := os.ReadDir(folder)
	if err != nil {
		return nil, err
	}
	present := map[string]bool{}
	for _, entry := range entries {
		if !entry.IsDir() {
			continue
		}
		name := entry.Name()
		present[name] = true
		_, listed := excused[name]
		if !named[name] && !run[name] && !listed {
			faults = append(faults, dir+"/"+name+" is named by no journey")
		}
		if listed && named[name] {
			faults = append(faults, dir+"/"+name+" is named by a journey and also excused")
		}
	}
	for _, name := range slices.Sorted(maps.Keys(excused)) {
		if !present[name] {
			faults = append(faults, dir+"/"+name+" is excused and does not exist")
		}
	}
	return faults, nil
}
