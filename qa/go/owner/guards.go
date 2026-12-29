package owner

import (
	"encoding/json"
	"io"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"unicode"
	"unicode/utf16"
)

// DefaultGuards returns the real guards of a launch against the installed app, each ported from
// rightkit-qa: the armed-snapshot check (RequireArmed), the installed-location rule
// (RequireInstalledFile), the owner-pass check (RequireOwnerPass), the fresh-start data hold
// (HoldDataRoots) and the foreground watch of a hidden launch (StartFocusWatch). The
// RunningProcesses hook stays nil (the tasklist / ps default).
func DefaultGuards() Guards {
	return Guards{
		RequireArmed:     RequireArmed,
		RequireInstalled: RequireInstalledFile,
		RequirePass:      RequireOwnerPass,
		HoldDataRoots:    HoldDataRoots,
		StartFocusWatch:  func() FocusWatch { return StartFocusWatch(true) },
	}
}

// ------------------------------------------------------------------- installed-location rule

// osKind selects an operating system's installed-app locations (injected in tests).
type osKind int

const (
	osOther osKind = iota
	osMac
	osWindows
)

func currentOS() osKind {
	switch runtime.GOOS {
	case "darwin":
		return osMac
	case "windows":
		return osWindows
	}
	return osOther
}

// InstalledDirsEnv is a `;`-separated list of product folder names under %LOCALAPPDATA% that each
// hold an installed app (Windows only), read next to the names the config declares.
const InstalledDirsEnv = "RIGHTKIT_QA_INSTALLED_DIRS"

func absoluteText(os osKind, text string) bool {
	if os == osWindows {
		return len(text) >= 3 && isASCIILetter(text[0]) && text[1] == ':' && (text[2] == '\\' || text[2] == '/') ||
			strings.HasPrefix(text, `\\`)
	}
	return strings.HasPrefix(text, "/")
}

func isASCIILetter(b byte) bool { return b >= 'a' && b <= 'z' || b >= 'A' && b <= 'Z' }

// productDirNameOK is installed::product_dir_name_ok: one folder name, non-empty, not . or .., no
// \ / or :, no control character, at most 255 UTF-16 units.
func productDirNameOK(name string) bool {
	name = strings.TrimSpace(name)
	if name == "" || name == "." || name == ".." || len(utf16.Encode([]rune(name))) > 255 {
		return false
	}
	for _, r := range name {
		if unicode.IsControl(r) || r == '\\' || r == '/' || r == ':' {
			return false
		}
	}
	return true
}

// installedRootsWith is installed::installed_roots_with: the installed-app locations of os, as
// text. Unset, empty or relative values are skipped; on Windows each valid product name adds the
// root %LOCALAPPDATA%\<name> (deduplicated without case); %LOCALAPPDATA% itself is never a root.
func installedRootsWith(os osKind, lookup func(string) (string, bool), home string, productDirs []string) []string {
	var roots []string
	switch os {
	case osMac:
		roots = append(roots, "/Applications")
		if absoluteText(os, home) {
			roots = append(roots, strings.TrimRight(home, "/")+"/Applications")
		}
	case osWindows:
		for _, key := range []string{"ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"} {
			if v, ok := lookup(key); ok && absoluteText(os, v) {
				roots = append(roots, v)
			}
		}
		if v, ok := lookup("LOCALAPPDATA"); ok && absoluteText(os, v) {
			base := strings.TrimRight(v, `\/`)
			roots = append(roots, base+`\Programs`)
			var fromEnv []string
			if list, ok := lookup(InstalledDirsEnv); ok {
				for _, n := range strings.Split(list, ";") {
					if n = strings.TrimSpace(n); productDirNameOK(n) {
						fromEnv = append(fromEnv, n)
					}
				}
			}
			seen := []string{"programs"}
			var names []string
			for _, n := range productDirs {
				if n = strings.TrimSpace(n); productDirNameOK(n) {
					names = append(names, n)
				}
			}
			names = append(names, fromEnv...)
			for _, name := range names {
				key := strings.ToLower(name)
				dup := false
				for _, s := range seen {
					dup = dup || s == key
				}
				if !dup {
					seen = append(seen, key)
					roots = append(roots, base+`\`+name)
				}
			}
		}
	}
	return roots
}

const plainPathLimit = 200

func isReservedDeviceName(component string) bool {
	stem, _, _ := strings.Cut(component, ".")
	stem = strings.ToUpper(stem)
	switch stem {
	case "CON", "PRN", "AUX", "NUL":
		return true
	}
	return (strings.HasPrefix(stem, "COM") || strings.HasPrefix(stem, "LPT")) && len(stem) == 4 && stem[3] >= '1' && stem[3] <= '9'
}

// plainPathText is util::plain_path_text: the ordinary form of a Windows verbatim path text
// (`\\?\C:\dir` is `C:\dir`, `\\?\UNC\s\x` is `\\s\x`), left verbatim when the ordinary form would
// mean something else or not work. Text that is not verbatim is returned unchanged.
func plainPathText(text string) string {
	var plain, rest string
	if unc, ok := strings.CutPrefix(text, `\\?\UNC\`); ok {
		plain, rest = `\\`+unc, unc
	} else if r, ok := strings.CutPrefix(text, `\\?\`); ok {
		if !(len(r) >= 3 && isASCIILetter(r[0]) && r[1] == ':' && r[2] == '\\') {
			return text
		}
		plain, rest = r, r[3:]
	} else {
		return text
	}
	if len([]rune(plain)) > plainPathLimit {
		return text
	}
	comps := strings.Split(rest, `\`)
	for i, c := range comps {
		if c == "" {
			if i == len(comps)-1 && len(rest) <= 3 {
				continue
			}
			return text
		}
		bad := strings.HasSuffix(c, ".") && c != "." || strings.HasSuffix(c, " ") || c == "." || c == ".." || isReservedDeviceName(c)
		for _, ch := range c {
			if unicode.IsControl(ch) || strings.ContainsRune(`<>:"|?*/`, ch) {
				bad = true
			}
		}
		if bad {
			return text
		}
	}
	return plain
}

// foldPath is installed::fold: the lexical form for comparison, verbatim prefix dropped,
// separators unified (Windows), . and .. resolved, case folded (macOS and Windows).
func foldPath(os osKind, text string) []string {
	if os == osWindows {
		text = strings.ReplaceAll(plainPathText(text), `\`, "/")
	}
	parts := []string{}
	for _, seg := range strings.Split(text, "/") {
		switch seg {
		case "", ".":
		case "..":
			if len(parts) > 0 {
				parts = parts[:len(parts)-1]
			}
		default:
			if os != osOther {
				seg = strings.ToLower(seg)
			}
			parts = append(parts, seg)
		}
	}
	return parts
}

// installedRootOf is installed::installed_root_of: the root candidate sits under (or equals).
func installedRootOf(os osKind, candidate string, roots []string) (string, bool) {
	c := foldPath(os, candidate)
	for _, root := range roots {
		r := foldPath(os, root)
		if len(r) > 0 && len(c) >= len(r) {
			same := true
			for i := range r {
				same = same && c[i] == r[i]
			}
			if same {
				return root, true
			}
		}
	}
	return "", false
}

func homeFromEnv(lookup func(string) (string, bool)) string {
	if v, ok := lookup("HOME"); ok {
		return v
	}
	if v, ok := lookup("USERPROFILE"); ok {
		return v
	}
	return ""
}

func osLookup(key string) (string, bool) { return os.LookupEnv(key) }

// requireInstalled is require_installed with everything injected: resolved is the binary's real
// path (symlinks and .. resolved).
func requireInstalled(os osKind, resolved string, lookup func(string) (string, bool), productDirs []string) error {
	roots := installedRootsWith(os, lookup, homeFromEnv(lookup), productDirs)
	if _, ok := installedRootOf(os, resolved, roots); ok {
		return nil
	}
	return errf("%s is not under an installed-apps location; the owner door is driven on the installed package output, never a build output", resolved)
}

// RequireInstalledFile is require_installed: refuse a binary that is not under an installed-apps
// location (/Applications, ~/Applications, ProgramFiles, %LOCALAPPDATA%\Programs or a declared
// %LOCALAPPDATA%\<product> folder). The binary must exist: its real path is compared.
func RequireInstalledFile(binary string, productDirs []string) error {
	resolved, err := filepath.EvalSymlinks(binary)
	if err != nil {
		return errf("cannot resolve %s: %v", binary, err)
	}
	if abs, err := filepath.Abs(resolved); err == nil {
		resolved = abs
	}
	return requireInstalled(currentOS(), plainPathText(resolved), osLookup, productDirs)
}

// ---------------------------------------------------------------------- armed snapshot

// MarkerEnv is the variable through which a runner tells a scenario worker which armed snapshot it
// runs under: the path of the restore marker.
const MarkerEnv = "RIGHTKIT_QA_SNAPSHOT_MARKER"

const (
	markerSchema = 1
	stateArmed   = "armed"
	heldDir      = "held"
)

type markerRoot struct {
	Index    *uint64  `json:"index"`
	LivePath *string  `json:"livePath"`
	Exclude  []string `json:"exclude"`
}

// armedMarker is the part of the restore marker (snapshot.rs Marker) the owner launch reads.
type armedMarker struct {
	Schema       *uint32      `json:"schema"`
	State        string       `json:"state"`
	OwnerPid     *uint32      `json:"ownerPid"`
	OwnerCommand *string      `json:"ownerCommand"`
	SnapshotDir  *string      `json:"snapshotDir"`
	Roots        []markerRoot `json:"roots"`
}

var (
	armedMu      sync.Mutex
	armedMarkers []string
)

// RegisterArmedMarker records the restore marker of a snapshot this process armed (the Rust
// in-process registry of snapshot::arm); ArmSnapshot calls it.
func RegisterArmedMarker(markerPath string) {
	armedMu.Lock()
	armedMarkers = append(armedMarkers, markerPath)
	armedMu.Unlock()
}

// ArmedMarkerPath is snapshot::armed_marker_path: the first marker armed in this process, or "".
func ArmedMarkerPath() string {
	armedMu.Lock()
	defer armedMu.Unlock()
	if len(armedMarkers) == 0 {
		return ""
	}
	return armedMarkers[0]
}

// readMarker is snapshot::read_marker: the marker must be a complete restore marker of schema 1
// (every required field present and well-typed, no unknown ownerProgress field) whose custody
// progress validates (coordinator::validate). See parseSnapMarker.
func readMarker(path string) (armedMarker, error) {
	m, err := readSnapMarker(path)
	if err != nil {
		return armedMarker{}, err
	}
	return m.armed(), nil
}

// markerOwnerAlive is snapshot::owner_alive: the owning process runs and, when the marker recorded
// its command, still has it.
func markerOwnerAlive(m armedMarker, self uint32, alive func(uint32) bool, fingerprint func(uint32) (string, bool)) bool {
	pid := *m.OwnerPid
	if pid == self {
		return true
	}
	if !alive(pid) {
		return false
	}
	if m.OwnerCommand == nil {
		return true
	}
	fp, ok := fingerprint(pid)
	return ok && fp == *m.OwnerCommand
}

const noSnapshotArmed = "refusing to launch: no verified snapshot is armed. QA runs on the owner's real data (rightkit#1437) and must snapshot and restore it: declare [snapshot] in rightkit-qa.toml and run through rightkit-qa (the runner arms the snapshot and passes RIGHTKIT_QA_SNAPSHOT_MARKER)"

func requireArmed(registered string, envPath string, read func(string) (armedMarker, error), ownerAlive func(armedMarker) bool) error {
	if registered != "" {
		return nil
	}
	if envPath != "" {
		if m, err := read(envPath); err == nil && m.State == stateArmed && ownerAlive(m) {
			return nil
		}
	}
	return errf("%s", noSnapshotArmed)
}

// RequireArmed is snapshot::require_armed: refuse a launch on the owner's real data unless a
// verified snapshot is armed, in this process (RegisterArmedMarker) or (a scenario worker) named
// by RIGHTKIT_QA_SNAPSHOT_MARKER, which must pass the full custody validation (readMarker: complete
// schema-1 marker, consistent progress) and still be `armed` with a live owner.
func RequireArmed() error {
	env, _ := os.LookupEnv(MarkerEnv)
	return requireArmed(ArmedMarkerPath(), env, readMarker, func(m armedMarker) bool {
		return markerOwnerAlive(m, uint32(os.Getpid()), processAlive, processFingerprint)
	})
}

// ------------------------------------------------------------------------- owner pass

// RequireOwnerPass is require_pass: the owner pass files (pass.json and pass.sig) must exist in the
// platform's owner-pass folder. Nothing makes a pass any more, so a machine without
// one is told to use the app's dev entry.
func RequireOwnerPass(app string) error {
	_ = app
	dir, ok := ownerPassDir()
	return requirePassFiles(dir, ok, func(p string) bool {
		fi, err := os.Stat(p)
		return err == nil && fi.Mode().IsRegular()
	})
}

func requirePassFiles(dir string, found bool, isFile func(string) bool) error {
	if !found {
		return errf("this platform has no owner pass location")
	}
	for _, name := range []string{"pass.json", "pass.sig"} {
		if !isFile(filepath.Join(dir, name)) {
			return errf("the owner pass is retired, and nothing makes one: drive the app through its `<app>-dev` entry with `right-ctl qa open` (docs/RUNNING-JOURNEYS.md) (%s is missing)", filepath.Join(dir, name))
		}
	}
	return nil
}

// ------------------------------------------------------------------- fresh-start data hold

func copyTree(from, to string) error {
	fi, err := os.Lstat(from)
	if err != nil {
		return err
	}
	if fi.Mode()&os.ModeSymlink != 0 {
		return errf("%s is a link; fresh_start will not move it", from)
	}
	if fi.IsDir() {
		if err := os.MkdirAll(to, 0o755); err != nil {
			return err
		}
		entries, err := os.ReadDir(from)
		if err != nil {
			return err
		}
		for _, e := range entries {
			if err := copyTree(filepath.Join(from, e.Name()), filepath.Join(to, e.Name())); err != nil {
				return err
			}
		}
		return nil
	}
	src, err := os.Open(from)
	if err != nil {
		return err
	}
	defer src.Close()
	dst, err := os.OpenFile(to, os.O_CREATE|os.O_TRUNC|os.O_WRONLY, fi.Mode().Perm())
	if err != nil {
		return err
	}
	if _, err := io.Copy(dst, src); err != nil {
		dst.Close()
		return err
	}
	return dst.Close()
}

func removeTree(path string) error {
	fi, err := os.Lstat(path)
	if err != nil {
		return err
	}
	if fi.IsDir() {
		return os.RemoveAll(path)
	}
	return os.Remove(path)
}

func moveAside(from, to string) error {
	if err := os.MkdirAll(filepath.Dir(to), 0o755); err != nil {
		return err
	}
	if os.Rename(from, to) == nil {
		return nil
	}
	if err := copyTree(from, to); err != nil {
		_ = removeTree(to)
		return err
	}
	return removeTree(from)
}

func clearRoot(live, dest string, exclude []string) error {
	if err := moveAside(live, dest); err != nil {
		return err
	}
	for _, rel := range exclude {
		kept := filepath.Join(dest, rel)
		if _, err := os.Lstat(kept); err == nil {
			if err := moveAside(kept, filepath.Join(live, rel)); err != nil {
				return err
			}
		}
	}
	return nil
}

// HoldDataRoots is hold_data_roots: for a fresh start, move every live data root of the armed
// snapshot into <snapshotDir>/held/<index> (a root already held has its live copy discarded), so
// the app starts empty and the restore puts the owner's data back.
func HoldDataRoots() error {
	path := ArmedMarkerPath()
	if path == "" {
		path, _ = os.LookupEnv(MarkerEnv)
	}
	return holdDataRootsAt(path)
}

func holdDataRootsAt(markerPath string) error {
	if markerPath == "" {
		return errf("fresh_start needs an armed snapshot to hold the real data; none is armed")
	}
	b, err := os.ReadFile(markerPath)
	if err != nil {
		return &Error{Msg: err.Error(), Cause: err}
	}
	var m armedMarker
	if err := json.Unmarshal(b, &m); err != nil {
		return &Error{Msg: err.Error(), Cause: err}
	}
	if m.State != stateArmed {
		return errf("fresh_start needs an armed snapshot; the restore marker is not armed")
	}
	if m.SnapshotDir == nil {
		return errf("the restore marker names no snapshot folder")
	}
	holding := filepath.Join(*m.SnapshotDir, heldDir)
	if len(m.Roots) == 0 {
		return errf("fresh_start has no data roots to hold: the snapshot lists none")
	}
	for _, root := range m.Roots {
		if root.Index == nil {
			return errf("a snapshot root has no index")
		}
		if root.LivePath == nil {
			return errf("a snapshot root has no live path")
		}
		live := *root.LivePath
		if _, err := os.Lstat(live); err != nil {
			continue
		}
		idx := strconv.FormatUint(*root.Index, 10)
		held := filepath.Join(holding, idx)
		if _, err := os.Stat(held); err == nil {
			discard := filepath.Join(holding, idx+"-discard")
			if _, err := os.Stat(discard); err == nil {
				if err := removeTree(discard); err != nil {
					return &Error{Msg: err.Error(), Cause: err}
				}
			}
			if err := clearRoot(live, discard, root.Exclude); err != nil {
				return &Error{Msg: err.Error(), Cause: err}
			}
			if err := removeTree(discard); err != nil {
				return &Error{Msg: err.Error(), Cause: err}
			}
		} else if err := clearRoot(live, held, root.Exclude); err != nil {
			return &Error{Msg: err.Error(), Cause: err}
		}
	}
	return nil
}
