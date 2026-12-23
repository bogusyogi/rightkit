package owner

// Where the installed app is, and the refusal to take it for a tester build (owner_launch.rs installed_binary,
// tester_binary, refuse_installed; control.rs resolve_bundle_executable).

import (
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"time"
)

// InstalledBinary is installed_binary on Windows and macOS: the executable of the installed app, found by the file name
// of [ui] binaries under the product folders (QaConfig.InstalledDirs). The Linux rule is not ported: Linux is an error.
func InstalledBinary(c QaConfig) (string, error) {
	configured := c.UIBinary()
	if configured == "" {
		return "", errf("the QA config names no [ui] binaries entry for this platform")
	}
	exe := filepath.Base(configured)
	dirs := c.InstalledProductDirs()
	switch runtime.GOOS {
	case "darwin":
		return findInBundles("/Applications", exe, dirs, bundleExecutable)
	case "windows":
		base := os.Getenv("LOCALAPPDATA")
		if !filepath.IsAbs(base) {
			return "", errf("LOCALAPPDATA is not an absolute path; the installed app cannot be located")
		}
		return findInFolders(base, exe, dirs)
	}
	return "", errf("an installed app is located on Windows and macOS only")
}

func findInFolders(base, exe string, dirs []string) (string, error) {
	if len(dirs) == 0 {
		return "", errf("the QA config names no installed product folder ([ui] installed_dirs or a productName)")
	}
	searched := make([]string, 0, len(dirs))
	for _, dir := range dirs {
		candidate := filepath.Join(base, dir, exe)
		if isRegularFile(candidate) {
			return candidate, nil
		}
		searched = append(searched, filepath.Join(base, dir))
	}
	return "", errf("no installed copy of %s under %s: install the package output first", exe, strings.Join(searched, ", "))
}

func findInBundles(applications, exe string, dirs []string, resolve func(string) string) (string, error) {
	if len(dirs) == 0 {
		return "", errf("the QA config names no installed product name ([ui] installed_dirs or a productName)")
	}
	searched := make([]string, 0, len(dirs))
	for _, dir := range dirs {
		if !productDirNameOK(dir) {
			return "", errf("installed product name %q is not one folder name", dir)
		}
		bundle := filepath.Join(applications, strings.TrimSpace(dir)+".app")
		searched = append(searched, bundle)
		if info, err := os.Stat(bundle); err != nil || !info.IsDir() {
			continue
		}
		if found := resolve(bundle); found != "" {
			return found, nil
		}
		if fallback := filepath.Join(bundle, "Contents", "MacOS", exe); isRegularFile(fallback) {
			return fallback, nil
		}
	}
	return "", errf("no installed copy of %s under %s: install the package output first", exe, strings.Join(searched, ", "))
}

// bundleExecutable is the executable CFBundleExecutable names in bundle, or "".
func bundleExecutable(bundle string) string {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	out, err := exec.CommandContext(ctx, "plutil", "-extract", "CFBundleExecutable", "raw", "-o", "-",
		filepath.Join(bundle, "Contents", "Info.plist")).Output()
	if err != nil {
		return ""
	}
	name := strings.TrimSpace(string(out))
	if name == "" || name == "." || name == ".." || strings.ContainsAny(name, "/\x00") {
		return ""
	}
	path := filepath.Join(bundle, "Contents", "MacOS", name)
	if !isRegularFile(path) {
		return ""
	}
	return path
}

// TesterBinary is tester_binary: named, the value of the variable envKey, as the tester build's executable. Empty is
// BLOCKED, and so is the installed app, which would ignore a disposable folder and open the owner's real data.
func TesterBinary(c QaConfig, envKey, named string) (string, error) {
	if named == "" {
		return "", errf("BLOCKED: set %s to the tester build's executable; the installed app ignores the disposable folder, so it is never driven here", envKey)
	}
	installed, err := InstalledBinary(c)
	if err != nil {
		return "", errf("resolve the installed app: %v", err)
	}
	if err := refuseTheInstalled(named, installed); err != nil {
		return "", err
	}
	return named, nil
}

// refuseTheInstalled compares the resolved paths and the files themselves: a path that differs only in letter case, or
// a hard link, is still the installed app.
func refuseTheInstalled(binary, installed string) error {
	a, err := canonicalPlain(binary)
	if err != nil {
		return errf("resolve %s: %v", binary, err)
	}
	b, err := canonicalPlain(installed)
	if err != nil {
		return errf("resolve %s: %v", installed, err)
	}
	ai, err := os.Stat(a)
	if err != nil {
		return errf("resolve %s: %v", binary, err)
	}
	bi, err := os.Stat(b)
	if err != nil {
		return errf("resolve %s: %v", installed, err)
	}
	if a == b || os.SameFile(ai, bi) {
		return errf("BLOCKED: the named binary is the installed app; the disposable folder would be ignored")
	}
	return nil
}
