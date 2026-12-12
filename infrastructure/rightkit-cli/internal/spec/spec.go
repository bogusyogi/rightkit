// Package spec is rightkit.json: the one file an application writes by hand
// to say what is specific to itself. Everything else an application commits
// for the build (gate.json, rust-toolchain.toml, the CI workflow) is generated
// from it and from RightKit's policy.
//
// Validation here is structural only: is the file well formed, and can the
// generator write a step list from it. Whether the application meets the app
// standard is judged by one program only, RustRight's gate-standard, run as
// the machine's floor. No rule of the standard is implemented twice.
package spec

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

const File = "rightkit.json"

type Spec struct {
	Schema     int         `json:"schema"`
	RightKit   string      `json:"rightkit"` // the RightKit version that generated the committed files; written by `rightkit sync`
	App        string      `json:"app"`
	Visibility string      `json:"visibility"` // "public" or "private"
	CI         *CI         `json:"ci,omitempty"`
	Env        []string    `json:"env,omitempty"`
	Node       *Node       `json:"node,omitempty"`
	Checks     []Check     `json:"checks,omitempty"`
	Workspaces []Workspace `json:"workspaces"`
	Release    *Release    `json:"release,omitempty"`
}

// CI is a public repository's CI: which systems its workflow builds on, and the branch it is started on.
type CI struct {
	Systems []string `json:"systems,omitempty"`
	Ref     string   `json:"ref,omitempty"`
}

// Node is the repository's Node project as Class A sees it: its packages are installed once for the checks, and
// the type check runs as a check, before anything compiles.
type Node struct {
	Dir       string   `json:"dir,omitempty"`
	Typecheck string   `json:"typecheck,omitempty"` // default "pnpm exec tsc --noEmit"
	Reads     []string `json:"reads"`               // what the type check reads
}

type Check struct {
	ID       string   `json:"id"`
	Cmd      string   `json:"cmd"`
	Dir      string   `json:"dir,omitempty"`
	Reads    []string `json:"reads"`
	Files    []string `json:"files,omitempty"`
	Systems  []string `json:"systems,omitempty"`
	TimeoutS int      `json:"timeout_s,omitempty"`
}

type Step struct {
	Cmd     string   `json:"cmd"`
	Reads   []string `json:"reads,omitempty"`
	Outputs []string `json:"outputs,omitempty"`
	Systems []string `json:"systems,omitempty"`
}

type Frontend struct {
	Reads []string `json:"reads"`           // the frontend's sources, from the repository's root
	Build string   `json:"build,omitempty"` // default "pnpm exec vite build"
	Dist  string   `json:"dist,omitempty"`  // default "dist", from the workspace's folder
}

// Package is how a workspace's built programs become the files that are released.
type Package struct {
	Bundle    []Step              `json:"bundle,omitempty"` // the app's bundling commands; a Tauri workspace has a default
	Artifacts map[string][]string `json:"artifacts"`        // by system: patterns, from the build folder, of the files to release
	Sign      bool                `json:"sign,omitempty"`   // sign the artifacts with the machine's sealed signer before they are collected
}

type Workspace struct {
	ID       string   `json:"id"`
	Kind     string   `json:"kind"` // rust, tauri, go, custom
	Dir      string   `json:"dir,omitempty"`
	Reads    []string `json:"reads"`
	Systems  []string `json:"systems,omitempty"`
	TimeoutS int      `json:"timeout_s,omitempty"`

	// rust and tauri
	Manifest string   `json:"manifest,omitempty"` // a Cargo.toml below the workspace's folder, when the folder itself has none
	OnePass  *bool    `json:"one_pass,omitempty"` // lint while compiling; default true
	Lib      *bool    `json:"lib,omitempty"`      // the workspace has a library target; default true
	Doctests bool     `json:"doctests,omitempty"`
	Features []string `json:"features,omitempty"`
	Tests    string   `json:"tests,omitempty"` // "run" (default) or "compile-only": compiled here, run against the installed app elsewhere

	// tauri
	TauriDir string    `json:"tauri_dir,omitempty"` // the folder of tauri.conf.json, from the workspace's folder; default src-tauri
	Frontend *Frontend `json:"frontend,omitempty"`
	Sidecars []string  `json:"sidecars,omitempty"` // programs this workspace builds that the bundler ships beside the app

	// custom: every step is the application's own
	Setup     []Step   `json:"setup,omitempty"`
	B         []string `json:"b,omitempty"`
	Build     []string `json:"build,omitempty"`
	TestSteps []string `json:"test_steps,omitempty"`

	Package *Package `json:"package,omitempty"`
}

// Release says where the version comes from and where released files go.
type Release struct {
	Version VersionSource `json:"version"`
	Publish Publish       `json:"publish"`
}

// VersionSource is a JSON file and pointer, or a Cargo manifest whose [package] or [workspace.package] has the version.
type VersionSource struct {
	File    string `json:"file,omitempty"`
	Pointer string `json:"pointer,omitempty"`
	Cargo   string `json:"cargo,omitempty"`
}

// Publish is the destination. "dir": a folder named by an environment variable on the releasing machine (a synced
// bucket mount, a staging folder). "gh-release": a GitHub release of the repository, through gh.
type Publish struct {
	Kind    string `json:"kind"`
	RootEnv string `json:"root_env,omitempty"`
}

var (
	idRe      = regexp.MustCompile(`^[a-z][a-z0-9-]{0,39}$`)
	envRe     = regexp.MustCompile(`^[A-Za-z_][A-Za-z0-9_]*$`)
	binRe     = regexp.MustCompile(`^[A-Za-z0-9_-]+$`)
	featureRe = regexp.MustCompile(`^[A-Za-z0-9_/+-]+$`)
	refRe     = regexp.MustCompile(`^[A-Za-z0-9._/][A-Za-z0-9._/-]*$`)
	systems   = map[string]bool{"windows": true, "macos": true, "linux": true}
	kinds     = map[string]bool{"rust": true, "tauri": true, "go": true, "custom": true}
)

// Systems is the systems a list names, in the gate's order; all three when it names none.
func Systems(list []string) []string {
	if len(list) == 0 {
		return []string{"linux", "macos", "windows"}
	}
	out := append([]string{}, list...)
	sort.Strings(out)
	return out
}

func badPath(p string) bool {
	n := strings.ReplaceAll(p, "\\", "/")
	if p == "" || strings.HasPrefix(n, "/") || (len(n) > 1 && n[1] == ':') {
		return true
	}
	for _, part := range strings.Split(n, "/") {
		if part == ".." {
			return true
		}
	}
	return false
}

// wholeRepo is true for a path that names the repository itself: the gate would then rerun the step on every commit.
func wholeRepo(p string) bool {
	return strings.Trim(path.Clean(strings.ReplaceAll(p, "\\", "/")), "./") == ""
}

type problems []string

func (p *problems) add(format string, args ...any) { *p = append(*p, fmt.Sprintf(format, args...)) }

func (p *problems) reads(where string, reads []string) {
	if len(reads) == 0 {
		p.add("%s: 'reads' names what it reads, and is not empty", where)
	}
	for _, r := range reads {
		if badPath(r) || wholeRepo(r) {
			p.add("%s: 'reads' path %q must be a file or folder inside the repository, not the repository itself", where, r)
		}
	}
}

func (p *problems) systems(where string, list []string) {
	for _, s := range list {
		if !systems[s] {
			p.add("%s: 'systems' is a list of \"windows\", \"macos\" and \"linux\", not %q", where, s)
		}
	}
}

// Parse reads and validates rightkit.json. The error names every problem found.
func Parse(text []byte) (*Spec, error) {
	var s Spec
	dec := json.NewDecoder(bytes.NewReader(text))
	dec.DisallowUnknownFields() // a misspelt key is a setting silently not applied
	if err := dec.Decode(&s); err != nil {
		return nil, fmt.Errorf("%s: %v", File, err)
	}
	var p problems
	if s.Schema != 1 {
		p.add("'schema' must be 1")
	}
	if !idRe.MatchString(s.App) {
		p.add("'app' is the application's short name: lower-case letters, digits and '-'")
	}
	if s.Visibility != "public" && s.Visibility != "private" {
		p.add("'visibility' is \"public\" or \"private\"")
	}
	if s.CI != nil {
		if s.Visibility != "public" {
			p.add("'ci' is for a public repository: a private repository is built on the owner's machines, not by public CI")
		}
		p.systems("ci", s.CI.Systems)
		if s.CI.Ref != "" && (!refRe.MatchString(s.CI.Ref) || strings.Contains(s.CI.Ref, "..")) {
			p.add("ci: 'ref' is a branch name")
		}
	}
	for _, name := range s.Env {
		if !envRe.MatchString(name) {
			p.add("env: %q is not a variable's name", name)
		}
	}
	if s.Node != nil {
		if s.Node.Dir != "" && badPath(s.Node.Dir) {
			p.add("node: 'dir' must be inside the repository")
		}
		p.reads("node", s.Node.Reads)
	}
	seen := map[string]bool{"standard": true}
	for i, c := range s.Checks {
		where := fmt.Sprintf("checks[%d]", i)
		if !idRe.MatchString(c.ID) || seen[c.ID] {
			p.add("%s: 'id' %q is missing, malformed, used twice, or the standard check's", where, c.ID)
		}
		seen[c.ID] = true
		if strings.TrimSpace(c.Cmd) == "" {
			p.add("%s needs a 'cmd'", where)
		}
		if c.Dir != "" && badPath(c.Dir) {
			p.add("%s: 'dir' must be inside the repository", where)
		}
		p.reads(where, c.Reads)
		p.systems(where, c.Systems)
	}
	if len(s.Workspaces) == 0 {
		p.add("'workspaces' names at least one workspace")
	}
	ids := map[string]bool{}
	for i := range s.Workspaces {
		w := &s.Workspaces[i]
		where := fmt.Sprintf("workspaces[%d] (%s)", i, w.ID)
		if !idRe.MatchString(w.ID) || ids[w.ID] {
			p.add("%s: 'id' is missing, malformed or used twice", where)
		}
		ids[w.ID] = true
		if !kinds[w.Kind] {
			p.add("%s: 'kind' is one of rust, tauri, go, custom", where)
		}
		if w.Dir != "" && badPath(w.Dir) {
			p.add("%s: 'dir' must be inside the repository", where)
		}
		p.reads(where, w.Reads)
		p.systems(where, w.Systems)
		if w.Tests != "" && w.Tests != "run" && w.Tests != "compile-only" {
			p.add("%s: 'tests' is \"run\" or \"compile-only\"", where)
		}
		if w.Manifest != "" && (badPath(w.Manifest) || path.Base(w.Manifest) != "Cargo.toml") {
			p.add("%s: 'manifest' is a Cargo.toml below the workspace's folder", where)
		}
		for _, f := range w.Features {
			if !featureRe.MatchString(f) {
				p.add("%s: feature %q is not a feature's name", where, f)
			}
		}
		for _, b := range w.Sidecars {
			if !binRe.MatchString(b) {
				p.add("%s: sidecar %q is a program's name, without a folder or an extension", where, b)
			}
		}
		rustLike := w.Kind == "rust" || w.Kind == "tauri"
		if !rustLike && (w.Manifest != "" || w.OnePass != nil || w.Lib != nil || w.Doctests || len(w.Features) > 0 || w.Tests != "") {
			p.add("%s: 'manifest', 'one_pass', 'lib', 'doctests', 'features' and 'tests' are for a rust or tauri workspace", where)
		}
		if (rustLike || w.Kind == "go") && (len(w.B) > 0 || len(w.Build) > 0 || len(w.TestSteps) > 0 || len(w.Setup) > 0) {
			p.add("%s: a %s workspace's steps are the standard's; 'setup', 'b', 'build' and 'test_steps' are for a custom workspace", where, w.Kind)
		}
		switch w.Kind {
		case "tauri":
			if w.Frontend == nil {
				p.add("%s: a tauri workspace names its 'frontend'", where)
			}
		case "custom":
			if len(w.B) == 0 {
				p.add("%s: a custom workspace names at least one 'b' step", where)
			}
		}
		if w.TauriDir != "" && (w.Kind != "tauri" || badPath(w.TauriDir)) {
			p.add("%s: 'tauri_dir' is a tauri workspace's folder of tauri.conf.json, inside the workspace", where)
		}
		if w.Frontend != nil {
			if w.Kind != "tauri" {
				p.add("%s: 'frontend' is for a tauri workspace", where)
			}
			p.reads(where+".frontend", w.Frontend.Reads)
			if w.Frontend.Dist != "" && badPath(w.Frontend.Dist) {
				p.add("%s: frontend 'dist' is a folder inside the workspace", where)
			}
		}
		if len(w.Sidecars) > 0 && (w.Kind != "tauri" || w.Package == nil) {
			p.add("%s: 'sidecars' are for a tauri workspace with a 'package'", where)
		}
		for j, st := range w.Setup {
			sw := fmt.Sprintf("%s.setup[%d]", where, j)
			p.reads(sw, st.Reads)
			if len(st.Outputs) == 0 {
				p.add("%s: a setup step declares its 'outputs'", sw)
			}
			p.systems(sw, st.Systems)
		}
		if w.Package != nil {
			pw := where + ".package"
			if len(w.Package.Artifacts) == 0 {
				p.add("%s: 'artifacts' names, by system, the files to release", pw)
			}
			for system, patterns := range w.Package.Artifacts {
				if !systems[system] || len(patterns) == 0 {
					p.add("%s: artifacts are listed under \"windows\", \"macos\" or \"linux\", each with at least one pattern", pw)
				}
				for _, pat := range patterns {
					if badPath(pat) {
						p.add("%s: artifact pattern %q is from the build folder, and stays inside it", pw, pat)
					}
				}
			}
			for j, st := range w.Package.Bundle {
				if strings.TrimSpace(st.Cmd) == "" {
					p.add("%s.bundle[%d] needs a 'cmd'", pw, j)
				}
				p.systems(fmt.Sprintf("%s.bundle[%d]", pw, j), st.Systems)
			}
		}
	}
	if s.Release != nil {
		v := s.Release.Version
		if (v.Cargo == "") == (v.File == "") || (v.File != "" && !strings.HasPrefix(v.Pointer, "/")) || badPath(v.Cargo+v.File) {
			p.add("release: 'version' is {\"cargo\": \"<Cargo.toml>\"} or {\"file\": \"<json file>\", \"pointer\": \"/path\"}")
		}
		switch s.Release.Publish.Kind {
		case "dir":
			if !envRe.MatchString(s.Release.Publish.RootEnv) {
				p.add("release: a \"dir\" destination names the variable that holds its folder in 'root_env'")
			}
		case "gh-release":
			if s.Visibility != "public" {
				p.add("release: \"gh-release\" is for a public repository")
			}
		default:
			p.add("release: 'publish.kind' is \"dir\" or \"gh-release\"")
		}
		packaged := false
		for _, w := range s.Workspaces {
			packaged = packaged || w.Package != nil
		}
		if !packaged {
			p.add("release: no workspace has a 'package', so there is nothing to release")
		}
	}
	if len(p) > 0 {
		return nil, fmt.Errorf("%s has %d problem(s):\n  %s", File, len(p), strings.Join(p, "\n  "))
	}
	return &s, nil
}

// FindRoot is the folder at or above dir that holds rightkit.json.
func FindRoot(dir string) (string, error) {
	dir, err := filepath.Abs(dir)
	if err != nil {
		return "", err
	}
	for d := dir; ; d = filepath.Dir(d) {
		if _, err := os.Stat(filepath.Join(d, File)); err == nil {
			return d, nil
		}
		if filepath.Dir(d) == d {
			return "", fmt.Errorf("no %s in %s or any folder above it", File, dir)
		}
	}
}

// Load reads the rightkit.json of the repository at root.
func Load(root string) (*Spec, error) {
	raw, err := os.ReadFile(filepath.Join(root, File))
	if err != nil {
		return nil, err
	}
	return Parse(raw)
}

// LoadCommit reads rightkit.json from the exact git commit (never the working tree).
func LoadCommit(root, commit string) (*Spec, error) {
	raw, err := exec.Command("git", "-C", root, "show", commit+":"+File).Output()
	if err != nil {
		return nil, fmt.Errorf("could not read %s from commit %s: %w", File, commit, err)
	}
	return Parse(raw)
}

// Workspace is the workspace of that id, or nil.
func (s *Spec) Workspace(id string) *Workspace {
	for i := range s.Workspaces {
		if s.Workspaces[i].ID == id {
			return &s.Workspaces[i]
		}
	}
	return nil
}

// OnePassOn, HasLib and Folder give a workspace's defaults.
func (w *Workspace) OnePassOn() bool { return w.OnePass == nil || *w.OnePass }
func (w *Workspace) HasLib() bool    { return w.Lib == nil || *w.Lib }
func (w *Workspace) Folder() string {
	if w.Dir == "" {
		return "."
	}
	return path.Clean(strings.ReplaceAll(w.Dir, "\\", "/"))
}

// TauriFolder is the folder that holds a Tauri workspace's tauri.conf.json, from the workspace's folder.
func (w *Workspace) TauriFolder() string {
	if w.TauriDir == "" {
		return "src-tauri"
	}
	return path.Clean(strings.ReplaceAll(w.TauriDir, "\\", "/"))
}
