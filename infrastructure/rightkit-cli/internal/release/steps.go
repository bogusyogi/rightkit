// Package release is everything RightKit does after the compile: the two
// small commands a package step runs inside a gate job (stage the sidecars,
// collect the artifacts), the floor the gate runs in Class A, and admission
// and publication of what the gate stored.
//
// None of it compiles, schedules or caches. The package steps are ordinary
// steps of the application's step list, so the gate runs them, keys them and
// stores their declared output; publication then takes those stored bytes and
// no others.
package release

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"sort"
	"strings"

	"rightkit/internal/generate"
	"rightkit/internal/spec"
)

const ManifestFile = "MANIFEST.json"

// Manifest is what a package is: content only. It names no commit, time, job or machine, so the same sources
// packaged twice give the same manifest, and nothing volatile reaches a file the gate keys or stores.
type Manifest struct {
	Schema    string `json:"schema"` // rightkit.package/1
	App       string `json:"app"`
	Workspace string `json:"workspace"`
	System    string `json:"system"`
	Arch      string `json:"arch"`
	Version   string `json:"version"`
	Files     []File `json:"files"`
}

type File struct {
	Name   string `json:"name"`
	Size   int64  `json:"size"`
	Sha256 string `json:"sha256"`
}

// System is this machine's system, as the gate names it.
func System() string {
	if runtime.GOOS == "darwin" {
		return "macos"
	}
	return runtime.GOOS
}

func Sha256File(path string) (string, int64, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", 0, err
	}
	defer f.Close()
	h := sha256.New()
	n, err := io.Copy(h, f)
	return hex.EncodeToString(h.Sum(nil)), n, err
}

func copyFile(src, dest string) error {
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()
	info, err := in.Stat()
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(dest), 0o755); err != nil {
		return err
	}
	out, err := os.OpenFile(dest, os.O_CREATE|os.O_TRUNC|os.O_WRONLY, info.Mode().Perm())
	if err != nil {
		return err
	}
	if _, err = io.Copy(out, in); err != nil {
		out.Close()
		return err
	}
	return out.Close()
}

// inJob is the workspace a package step is running for, and its build folder: the gate gives a step both.
func inJob() (root string, s *spec.Spec, w *spec.Workspace, target string, err error) {
	id, target := os.Getenv("GATE_WORKSPACE"), os.Getenv("GATE_TARGET_DIR")
	if id == "" || target == "" || os.Getenv("GATE_LANE") != "build" {
		return "", nil, nil, "", fmt.Errorf("this command is a step of a gate job (it reads GATE_WORKSPACE and GATE_TARGET_DIR); it is not run by hand")
	}
	if root, err = spec.FindRoot("."); err != nil {
		return
	}
	if s, err = spec.Load(root); err != nil {
		return
	}
	if w = s.Workspace(id); w == nil || w.Package == nil {
		return "", nil, nil, "", fmt.Errorf("rightkit.json has no workspace %q with a 'package'", id)
	}
	return root, s, w, target, nil
}

func exe(name string) string {
	if runtime.GOOS == "windows" {
		return name + ".exe"
	}
	return name
}

var hostLine = regexp.MustCompile(`(?m)^host:\s*(\S+)`)

// StageSidecars copies each program the workspace built for the bundler to where the bundler looks for it: the
// path the application's tauri.conf.json names under bundle.externalBin, with the target triple Tauri adds. The
// copy is in the gate's own copy of the commit, at a path the commit ignores; the commit's files are not touched.
func StageSidecars(out io.Writer) error {
	root, _, w, target, err := inJob()
	if err != nil {
		return err
	}
	said, err := exec.Command("rustc", "-vV").Output()
	m := hostLine.FindSubmatch(said)
	if err != nil || m == nil {
		return fmt.Errorf("rustc -vV did not name this machine's target: %v", err)
	}
	triple := string(m[1])
	confDir := filepath.Join(root, filepath.FromSlash(w.Folder()), filepath.FromSlash(w.TauriFolder()))
	var conf struct {
		Bundle struct {
			ExternalBin []string `json:"externalBin"`
		} `json:"bundle"`
	}
	raw, err := os.ReadFile(filepath.Join(confDir, "tauri.conf.json"))
	if err == nil {
		err = json.Unmarshal(raw, &conf)
	}
	if err != nil {
		return fmt.Errorf("tauri.conf.json: %v", err)
	}
	for _, bin := range w.Sidecars {
		entry := ""
		for _, e := range conf.Bundle.ExternalBin {
			if filepath.Base(filepath.FromSlash(e)) == bin {
				entry = e
			}
		}
		if entry == "" {
			return fmt.Errorf("rightkit.json names the sidecar %q, and tauri.conf.json's bundle.externalBin does not", bin)
		}
		src := filepath.Join(target, "release", exe(bin))
		dest := filepath.Join(confDir, exe(filepath.FromSlash(entry)+"-"+triple))
		if err := copyFile(src, dest); err != nil {
			return fmt.Errorf("sidecar %s: %v (the workspace's build step makes it; is it a member of the workspace?)", bin, err)
		}
		fmt.Fprintf(out, "staged %s\n", dest)
	}
	return nil
}

// Collect puts the files to release into the build folder's dist folder, which the step list declares as the
// package step's output, with a manifest of exactly what is there. A pattern that matches nothing fails the step:
// a package with a file missing is not a package.
func Collect(out io.Writer) error {
	root, s, w, target, err := inJob()
	if err != nil {
		return err
	}
	patterns := w.Package.Artifacts[System()]
	if len(patterns) == 0 {
		return fmt.Errorf("workspace %s declares no artifacts for %s: give the workspace or its bundle steps 'systems', or list the artifacts", w.ID, System())
	}
	version := ""
	if s.Release != nil {
		if version, err = VersionAt(root, s.Release.Version, nil); err != nil {
			return err
		}
	}
	dist := filepath.Join(target, generate.DistFolder)
	if err := os.RemoveAll(dist); err != nil {
		return err
	}
	man := Manifest{Schema: "rightkit.package/1", App: s.App, Workspace: w.ID, System: System(), Arch: runtime.GOARCH, Version: version, Files: []File{}}
	seen := map[string]string{}
	for _, pattern := range patterns {
		matches, err := filepath.Glob(filepath.Join(target, filepath.FromSlash(pattern)))
		if err != nil || len(matches) == 0 {
			return fmt.Errorf("artifact pattern %q matches nothing in the build folder: the package is incomplete", pattern)
		}
		sort.Strings(matches)
		for _, src := range matches {
			info, err := os.Stat(src)
			if err != nil || !info.Mode().IsRegular() {
				return fmt.Errorf("artifact %s is not a file: a folder is released as the archive the bundle step makes of it", src)
			}
			name := filepath.Base(src)
			if other, twice := seen[name]; twice {
				return fmt.Errorf("two artifacts are named %s (%s and %s)", name, other, src)
			}
			seen[name] = src
			if err := copyFile(src, filepath.Join(dist, name)); err != nil {
				return err
			}
			sum, size, err := Sha256File(filepath.Join(dist, name))
			if err != nil {
				return err
			}
			man.Files = append(man.Files, File{Name: name, Size: size, Sha256: sum})
		}
	}
	sort.Slice(man.Files, func(i, j int) bool { return man.Files[i].Name < man.Files[j].Name })
	raw, _ := json.MarshalIndent(man, "", "  ")
	if err := os.WriteFile(filepath.Join(dist, ManifestFile), append(raw, '\n'), 0o644); err != nil {
		return err
	}
	fmt.Fprintf(out, "collected %d file(s) for %s %s (%s) into %s\n", len(man.Files), s.App, version, System(), dist)
	return nil
}

var (
	tomlTable   = regexp.MustCompile(`^\s*\[([^\]]+)\]\s*$`)
	tomlVersion = regexp.MustCompile(`^\s*version\s*=\s*"([^"]+)"`)
)

// VersionAt is the application's version, from the file rightkit.json names. read gives a file's text by its path
// from the repository's root; nil reads the files under root.
func VersionAt(root string, v spec.VersionSource, read func(string) ([]byte, error)) (string, error) {
	if read == nil {
		read = func(rel string) ([]byte, error) { return os.ReadFile(filepath.Join(root, filepath.FromSlash(rel))) }
	}
	if v.Cargo != "" {
		raw, err := read(v.Cargo)
		if err != nil {
			return "", fmt.Errorf("version: %v", err)
		}
		table := ""
		for _, line := range strings.Split(string(raw), "\n") {
			if m := tomlTable.FindStringSubmatch(line); m != nil {
				table = strings.TrimSpace(m[1])
			} else if m := tomlVersion.FindStringSubmatch(line); m != nil && (table == "package" || table == "workspace.package") {
				return m[1], nil
			}
		}
		return "", fmt.Errorf("version: %s has no version under [package] or [workspace.package]", v.Cargo)
	}
	raw, err := read(v.File)
	if err != nil {
		return "", fmt.Errorf("version: %v", err)
	}
	var doc any
	if err := json.Unmarshal(raw, &doc); err != nil {
		return "", fmt.Errorf("version: %s: %v", v.File, err)
	}
	for _, key := range strings.Split(strings.TrimPrefix(v.Pointer, "/"), "/") {
		obj, ok := doc.(map[string]any)
		if !ok {
			return "", fmt.Errorf("version: %s has nothing at %s", v.File, v.Pointer)
		}
		doc = obj[key]
	}
	version, ok := doc.(string)
	if !ok || version == "" {
		return "", fmt.Errorf("version: %s has no text at %s", v.File, v.Pointer)
	}
	return version, nil
}
