package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
)

// Helper is a small Mac app, built from a Swift package, that the app carries inside it. right-package signs it.
type Helper struct {
	To         string         `json:"to"`      // the .app folder to make
	Package    string         `json:"package"` // the folder with Package.swift
	Product    string         `json:"product"`
	Archs      []string       `json:"archs"`
	Info       map[string]any `json:"info"`       // Info.plist: needs CFBundleIdentifier and LSMinimumSystemVersion; the rest has defaults
	Version    string         `json:"version"`    // the JSON file whose "version" is the app's
	Resources  []Resource     `json:"resources"`  // files or folders put in Contents/Resources
	AppIntents string         `json:"appIntents"` // the Swift module whose App Intents the system should find
	Profile    string         `json:"profile"`    // a provisioning profile
}

type Resource struct {
	From string `json:"from"`
	To   string `json:"to"`
}

var swiftName = regexp.MustCompile(`^[A-Za-z][A-Za-z0-9_-]*$`)

func (h Helper) problem(inside func(string) bool) string {
	text := func(key string) string { s, _ := h.Info[key].(string); return s }
	paths := []string{h.To, h.Package, h.Version}
	for _, r := range h.Resources {
		paths = append(paths, r.From, r.To)
	}
	if h.Profile != "" {
		paths = append(paths, h.Profile)
	}
	switch {
	case slices.ContainsFunc(paths, func(p string) bool { return !inside(p) }):
		return "needs to, package, version, resources and profile below this file"
	case !strings.HasSuffix(h.To, ".app"):
		return "is not an .app folder"
	case !swiftName.MatchString(h.Product) || h.AppIntents != "" && !swiftName.MatchString(h.AppIntents):
		return "needs the name of a Swift product, and of a module for appIntents"
	case len(h.Archs) == 0 || slices.ContainsFunc(h.Archs, func(a string) bool { return a != "arm64" && a != "x86_64" }):
		return "needs archs: arm64, x86_64 or both"
	case text("CFBundleIdentifier") == "" || text("LSMinimumSystemVersion") == "":
		return "needs CFBundleIdentifier and LSMinimumSystemVersion in info"
	case h.Info["CFBundleShortVersionString"] != nil || h.Info["CFBundleVersion"] != nil:
		return "takes its version from the file named in version, not from info"
	}
	return ""
}

// appVersion reads the version from a JSON file such as tauri.conf.json.
func appVersion(path string) (string, error) {
	var app struct{ Version string }
	text, err := os.ReadFile(path)
	if err != nil {
		return "", err
	}
	if err := json.Unmarshal(text, &app); err != nil || app.Version == "" {
		return "", fmt.Errorf("%s has no version: %v", path, err)
	}
	return app.Version, nil
}

// plist is the helper's Info.plist as JSON, which plutil turns into a property list.
func (h Helper) plist(root string) (executable string, info []byte, err error) {
	version, err := appVersion(filepath.Join(root, filepath.FromSlash(h.Version)))
	if err != nil {
		return "", nil, err
	}
	all := map[string]any{
		"CFBundleExecutable": h.Product, "CFBundleName": h.Product, "CFBundlePackageType": "APPL",
		"CFBundleShortVersionString": version, "CFBundleVersion": version,
	}
	for key, value := range h.Info {
		all[key] = value
	}
	executable, _ = all["CFBundleExecutable"].(string)
	if executable == "" || filepath.Base(executable) != executable {
		return "", nil, fmt.Errorf("CFBundleExecutable is %q", all["CFBundleExecutable"])
	}
	info, err = json.Marshal(all)
	return executable, info, err
}

// output runs a command, showing what it says while it works, and gives what it printed.
func output(name string, args ...string) (string, error) {
	var out bytes.Buffer
	command := exec.Command(name, args...)
	command.Stdout, command.Stderr = &out, os.Stderr
	if err := command.Run(); err != nil {
		return "", fmt.Errorf("%s %s: %w\n%s", name, strings.Join(args, " "), err, out.String())
	}
	return strings.TrimSpace(out.String()), nil
}

func (h Helper) build(root string) error {
	at := func(name string) string { return filepath.Join(root, filepath.FromSlash(name)) }
	executable, info, err := h.plist(root)
	if err != nil {
		return err
	}
	build := []string{"build", "-c", "release", "--package-path", at(h.Package), "--product", h.Product}
	for _, arch := range h.Archs {
		build = append(build, "--arch", arch)
	}
	if _, err := output("swift", build...); err != nil {
		return err
	}
	folder, err := output("swift", append(build, "--show-bin-path")...)
	if err != nil {
		return err
	}
	program := filepath.Join(folder, h.Product)
	have, err := output("lipo", "-archs", program)
	if err != nil {
		return err
	}
	got, want := strings.Fields(have), slices.Clone(h.Archs)
	slices.Sort(got)
	slices.Sort(want)
	if !slices.Equal(got, want) {
		return fmt.Errorf("was built for %v, not %v", got, want)
	}
	contents := filepath.Join(at(h.To), "Contents")
	if err := os.RemoveAll(at(h.To)); err != nil {
		return err
	}
	if err := errors.Join(copyFile(program, filepath.Join(contents, "MacOS", executable), 0o755),
		os.WriteFile(filepath.Join(contents, "Info.plist"), info, 0o644)); err != nil {
		return err
	}
	if _, err := output("plutil", "-convert", "xml1", filepath.Join(contents, "Info.plist")); err != nil {
		return err
	}
	for _, r := range h.Resources {
		if err := copyAll(at(r.From), filepath.Join(contents, "Resources", filepath.FromSlash(r.To))); err != nil {
			return err
		}
	}
	if h.AppIntents != "" {
		if err := h.intents(folder, filepath.Join(contents, "Resources")); err != nil {
			return fmt.Errorf("App Intents: %w", err)
		}
	}
	if h.Profile != "" {
		return copyFile(at(h.Profile), filepath.Join(contents, "embedded.provisionprofile"), 0o644)
	}
	return nil
}

// intents writes the description macOS reads to offer the helper's actions in Shortcuts. Xcode does this for its own
// projects; for a Swift package the same tool is run on what the compiler left behind.
func (h Helper) intents(folder, resources string) error {
	arch := h.Archs[0]
	left := filepath.Join(folder, "..", "..", "Intermediates.noindex")
	var sources string
	err := filepath.WalkDir(left, func(path string, _ fs.DirEntry, err error) error {
		slashed := filepath.ToSlash(path)
		if err == nil && filepath.Base(path) == h.AppIntents+".SwiftFileList" && strings.Contains(slashed, "/Release/") && strings.Contains(slashed, "/"+arch+"/") {
			sources = path
			return filepath.SkipAll
		}
		return err
	})
	if err != nil {
		return err
	}
	values, _ := filepath.Glob(filepath.Join(filepath.Dir(sources), "*.swiftconstvalues"))
	if sources == "" || len(values) == 0 {
		return fmt.Errorf("the build of %s left no values below %s", h.AppIntents, left)
	}
	compiler, err1 := output("xcrun", "--find", "swiftc")
	sdk, err2 := output("xcrun", "--sdk", "macosx", "--show-sdk-path")
	xcode, err3 := output("xcodebuild", "-version")
	if err := errors.Join(err1, err2, err3); err != nil {
		return err
	}
	first, _, _ := strings.Cut(xcode, "\n")
	list, err := os.CreateTemp("", "right-stage-*.list")
	if err != nil {
		return err
	}
	defer os.Remove(list.Name())
	_, err = list.WriteString(strings.Join(values, "\n") + "\n")
	if err = errors.Join(err, list.Close(), os.MkdirAll(resources, 0o755)); err != nil {
		return err
	}
	oldest, _ := h.Info["LSMinimumSystemVersion"].(string)
	if _, err := output(filepath.Join(filepath.Dir(compiler), "appintentsmetadataprocessor"),
		"--output", resources, "--toolchain-dir", filepath.Dir(filepath.Dir(filepath.Dir(compiler))), "--module-name", h.AppIntents,
		"--sdk-root", sdk, "--xcode-version", strings.TrimPrefix(first, "Xcode "), "--platform-family", "macOS",
		"--deployment-target", oldest, "--target-triple", arch+"-apple-macosx"+oldest,
		"--source-file-list", sources, "--swift-const-vals-list", list.Name(), "--force"); err != nil {
		return err
	}
	_, err = os.Stat(filepath.Join(resources, "Metadata.appintents", "extract.actionsdata"))
	return err
}

func copyFile(from, to string, mode fs.FileMode) error {
	file, err := os.Open(from)
	if err != nil {
		return err
	}
	defer file.Close()
	return write(to, file, "", mode)
}

// copyAll copies a file, or a folder of plain files.
func copyAll(from, to string) error {
	return filepath.WalkDir(from, func(path string, item fs.DirEntry, err error) error {
		if err != nil || item.IsDir() {
			return err
		}
		if !item.Type().IsRegular() {
			return fmt.Errorf("%s is not a plain file", path)
		}
		name, err := filepath.Rel(from, path)
		if err != nil {
			return err
		}
		return copyFile(path, filepath.Join(to, name), 0o644)
	})
}
