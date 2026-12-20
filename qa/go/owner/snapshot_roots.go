package owner

import (
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"strings"
)

// snapFolders are the account's folders as the operating system answers them (never the
// environment): Home everywhere, Roaming and Local on Windows.
type snapFolders struct {
	Home, Roaming, Local string
}

// snapDirs is rightkit_fs::AppDirs for one app.
type snapDirs struct {
	Data, Config, Local, Cache, Home string
}

// suiteOrgDir is rightkit_roots::SUITE_DIR_NAME.
const suiteOrgDir = "Orthic Labs"

// layoutAppDirs is AppDirs::resolve (release shape, no legacy names) over the account's folders
// of goos: the per-OS bases plus <org>/<name>, or <name> when flat.
func layoutAppDirs(goos string, f snapFolders, name string, flat bool) (snapDirs, error) {
	join := func(base string) string {
		if flat {
			return filepath.Join(base, name)
		}
		return filepath.Join(base, suiteOrgDir, name)
	}
	if f.Home == "" {
		return snapDirs{}, errf("cannot resolve the data folders of %s: the account home is unknown", name)
	}
	switch goos {
	case "windows":
		if f.Roaming == "" || f.Local == "" {
			return snapDirs{}, errf("cannot resolve the data folders of %s: the known folders are unknown", name)
		}
		return snapDirs{Data: join(f.Roaming), Config: join(f.Roaming), Local: join(f.Local), Cache: filepath.Join(join(f.Local), "Cache"), Home: f.Home}, nil
	case "darwin":
		support := filepath.Join(f.Home, "Library", "Application Support")
		return snapDirs{Data: join(support), Config: join(support), Local: join(support), Cache: join(filepath.Join(f.Home, "Library", "Caches")), Home: f.Home}, nil
	default:
		data := filepath.Join(f.Home, ".local", "share")
		return snapDirs{Data: join(data), Config: join(filepath.Join(f.Home, ".config")), Local: join(data), Cache: join(filepath.Join(f.Home, ".cache")), Home: f.Home}, nil
	}
}

func hasDotDotElement(p string) bool {
	for _, part := range strings.FieldsFunc(p, func(r rune) bool { return r == '/' || r == '\\' && runtime.GOOS == "windows" }) {
		if part == ".." {
			return true
		}
	}
	return false
}

func pathFold(s string) string {
	if runtime.GOOS == "windows" {
		return strings.ToLower(s)
	}
	return s
}

// pathParts is the Normal components of p (volume, root and `.` dropped).
func pathParts(p string) []string {
	rest := p[len(filepath.VolumeName(p)):]
	var out []string
	for _, part := range strings.FieldsFunc(rest, func(r rune) bool { return r == '/' || r == filepath.Separator }) {
		if part != "." {
			out = append(out, pathFold(part))
		}
	}
	return out
}

// pathHasPrefix is Path::starts_with: whole components, case folded on Windows.
func pathHasPrefix(p, prefix string) bool {
	if pathFold(filepath.VolumeName(p)) != pathFold(filepath.VolumeName(prefix)) {
		return false
	}
	a, b := pathParts(p), pathParts(prefix)
	if len(a) < len(b) {
		return false
	}
	for i := range b {
		if a[i] != b[i] {
			return false
		}
	}
	return true
}

func samePath(a, b string) bool { return pathHasPrefix(a, b) && pathHasPrefix(b, a) }

// pathRelUnder is Path::strip_prefix as `/`-separated text, in the case of p.
func pathRelUnder(p, root string) ([]string, bool) {
	if !pathHasPrefix(p, root) {
		return nil, false
	}
	rest := p[len(filepath.VolumeName(p)):]
	var parts []string
	for _, part := range strings.FieldsFunc(rest, func(r rune) bool { return r == '/' || r == filepath.Separator }) {
		if part != "." {
			parts = append(parts, part)
		}
	}
	return parts[len(pathParts(root)):], true
}

// checkRootSane is check_root_sane: an absolute path without `..`, at least three components deep,
// not the home, one of its ancestors or (a folder) a direct child of it, and not overlapping the
// managed QA root.
func checkRootSane(path, managed string, file bool, home string) error {
	if !filepath.IsAbs(path) || hasDotDotElement(path) {
		return errf("data root %s is not an absolute path without `..`", path)
	}
	if len(pathParts(path)) < 3 {
		return errf("data root %s is too shallow to be an app folder; refusing it", path)
	}
	if home != "" {
		direct := !file && samePath(filepath.Dir(path), home)
		if samePath(path, home) || pathHasPrefix(home, path) || direct {
			return errf("data root %s is the user's home, one of its ancestors or a direct child of it; refusing it", path)
		}
	}
	if pathHasPrefix(path, managed) || pathHasPrefix(managed, path) {
		return errf("data root %s overlaps the managed QA root %s; refusing it", path, managed)
	}
	return nil
}

// canonicalPlain is util::canonical_plain.
func canonicalPlain(p string) (string, error) {
	abs, err := filepath.Abs(p)
	if err != nil {
		return "", err
	}
	resolved, err := filepath.EvalSymlinks(abs)
	if err != nil {
		return "", err
	}
	return plainPathText(resolved), nil
}

// snapExtraEntry is extra_entry: `~/x` is under the account home; the entry names a file when it
// exists as one or, when absent, when its last component has an extension and it does not end
// with a separator.
func snapExtraEntry(raw, home string) (path string, file bool, err error) {
	forcedDir := strings.HasSuffix(raw, "/") || strings.HasSuffix(raw, `\`)
	rest, tilde := strings.CutPrefix(raw, "~/")
	if !tilde {
		rest, tilde = strings.CutPrefix(raw, `~\`)
	}
	if tilde {
		if home == "" {
			return "", false, errf("cannot resolve the account home for %q", raw)
		}
		path = filepath.Join(home, strings.TrimRight(rest, `/\`))
	} else {
		path = trimSeps(raw)
	}
	if fi, statErr := os.Lstat(path); statErr == nil {
		return path, fi.Mode().IsRegular(), nil
	}
	base := filepath.Base(path)
	return path, !forcedDir && strings.LastIndex(base, ".") > 0, nil
}

func trimSeps(s string) string {
	t := strings.TrimRight(s, `/\`)
	if t == "" {
		return s
	}
	return t
}

type snapRootSpec struct {
	path string
	file bool
}

// resolveSnapRoots is resolve_roots (without the macOS web-view roots, which ArmSnapshot refuses).
func resolveSnapRoots(env snapEnv, cfg SnapshotConfig, managed string) ([]snapRootSpec, error) {
	folders, err := env.folders()
	if err != nil {
		return nil, err
	}
	var paths []snapRootSpec
	if strings.TrimSpace(cfg.AppName) != "" {
		dirs, err := layoutAppDirs(runtime.GOOS, folders, cfg.AppName, cfg.Flat)
		if err != nil {
			return nil, err
		}
		paths = append(paths, snapRootSpec{dirs.Data, false}, snapRootSpec{dirs.Config, false}, snapRootSpec{dirs.Local, false})
		if cfg.IncludeCache {
			paths = append(paths, snapRootSpec{dirs.Cache, false})
		}
	}
	if cfg.SuiteShared {
		shared, err := env.suiteShared()
		if err != nil {
			return nil, errf("cannot resolve the suite shared folder: %v", err)
		}
		paths = append(paths, snapRootSpec{shared, false})
	}
	for _, p := range cfg.ExtraPaths {
		path, file, err := snapExtraEntry(p, folders.Home)
		if err != nil {
			return nil, err
		}
		paths = append(paths, snapRootSpec{path, file})
	}
	var resolved []snapRootSpec
	for _, r := range paths {
		p := r.path
		if err := checkRootSane(p, managed, r.file, folders.Home); err != nil {
			return nil, err
		}
		fi, statErr := os.Lstat(p)
		switch {
		case statErr != nil:
			// An absent root stays as given: the restore removes anything the run creates there.
		case fi.Mode()&os.ModeSymlink != 0:
			return nil, errf("data root %s is a symbolic link; refusing it", p)
		case r.file && !fi.Mode().IsRegular():
			return nil, errf("data root %s is not a file", p)
		case !r.file && !fi.IsDir():
			return nil, errf("data root %s is not a folder", p)
		default:
			c, err := canonicalPlain(p)
			if err != nil {
				return nil, errf("cannot resolve %s: %v", p, err)
			}
			p = c
		}
		dup := false
		for _, q := range resolved {
			dup = dup || q.path == p
		}
		if !dup {
			resolved = append(resolved, snapRootSpec{p, r.file})
		}
	}
	// A root inside another folder root is already covered by it.
	all := append([]snapRootSpec(nil), resolved...)
	kept := resolved[:0]
	for _, r := range resolved {
		covered := false
		for _, o := range all {
			if !o.file && o.path != r.path && pathHasPrefix(r.path, o.path) {
				covered = true
			}
		}
		if !covered {
			kept = append(kept, r)
		}
	}
	resolved = kept
	sort.SliceStable(resolved, func(i, j int) bool { return pathLess(resolved[i].path, resolved[j].path) })
	if len(resolved) == 0 && !cfg.HasAndroid {
		return nil, errf("[snapshot] resolves no data folder")
	}
	return resolved, nil
}

// pathLess orders paths component by component, as PathBuf's Ord does.
func pathLess(a, b string) bool {
	pa, pb := splitAll(a), splitAll(b)
	for i := 0; i < len(pa) && i < len(pb); i++ {
		if pa[i] != pb[i] {
			return pa[i] < pb[i]
		}
	}
	return len(pa) < len(pb)
}

func splitAll(p string) []string {
	return strings.FieldsFunc(p, func(r rune) bool { return r == '/' || r == filepath.Separator })
}

// resolveSnapExcludes is resolve_excludes: each root's [snapshot] exclude entries as `/`-separated
// paths relative to it. An entry under no folder root is ignored; one that is a root or holds a
// root is refused.
func resolveSnapExcludes(env snapEnv, cfg SnapshotConfig, roots []snapRootSpec) ([][]string, error) {
	folders, err := env.folders()
	if err != nil {
		return nil, err
	}
	out := make([][]string, len(roots))
	for _, raw := range cfg.Exclude {
		p, _, err := snapExtraEntry(raw, folders.Home)
		if err != nil {
			return nil, err
		}
		if c, cerr := canonicalPlain(p); cerr == nil {
			p = c
		}
		for i, r := range roots {
			if pathHasPrefix(r.path, p) {
				return nil, errf("[snapshot].exclude entry %q is or holds the data root %s; leave that root out instead", raw, r.path)
			}
			if r.file {
				continue
			}
			if rel, ok := pathRelUnder(p, r.path); ok {
				out[i] = append(out[i], strings.Join(rel, "/"))
			}
		}
	}
	return out, nil
}

// snapshotPath is live_app::snapshot_path: the resolved path; a missing folder stays as given.
func snapshotPath(p string) (string, error) {
	abs, err := filepath.Abs(p)
	if err != nil {
		abs = p
	}
	resolved, err := filepath.EvalSymlinks(abs)
	if err == nil {
		return plainPathText(resolved), nil
	}
	if errors.Is(err, fs.ErrNotExist) {
		return p, nil
	}
	return "", errf("GC-A10: cannot resolve snapshot path %s: %v", p, err)
}

// AssertDeclaredRoots is live_app::assert_declared_roots: an error unless [snapshot] extra_paths
// names every root in roots as a directory entry (a trailing separator; `~/` is the account home)
// before arming.
func AssertDeclaredRoots(snapshot SnapshotConfig, roots []string) error {
	return assertDeclaredRoots(snapAccountFolders, snapshot, roots)
}

func assertDeclaredRoots(folders func() (snapFolders, error), snapshot SnapshotConfig, roots []string) error {
	if len(roots) == 0 {
		return nil
	}
	f, err := folders()
	if err != nil {
		return errf("resolve the account home for [snapshot]: %v", err)
	}
	for _, want := range roots {
		required, err := snapshotPath(want)
		if err != nil {
			return err
		}
		found := false
		for _, entry := range snapshot.ExtraPaths {
			path := entry
			if rest, ok := strings.CutPrefix(entry, "~/"); ok {
				path = filepath.Join(f.Home, rest)
			} else if rest, ok := strings.CutPrefix(entry, `~\`); ok {
				path = filepath.Join(f.Home, rest)
			} else {
				path = filepath.FromSlash(entry)
			}
			if !filepath.IsAbs(path) || !(strings.HasSuffix(entry, "/") || strings.HasSuffix(entry, `\`)) {
				continue
			}
			got, err := snapshotPath(path)
			if err != nil {
				return err
			}
			if samePath(got, required) {
				found = true
				break
			}
		}
		if !found {
			return errf("GC-A10: [snapshot] must name the resolved root %s before arming", required)
		}
	}
	return nil
}
