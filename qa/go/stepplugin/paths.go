package stepplugin

import (
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
)

const (
	onWindows = runtime.GOOS == "windows"
	onMacOS   = runtime.GOOS == "darwin"
)

// join adds rel to base without cleaning either, so that `..` after a link means what the system says it means. A rel
// that is rooted replaces base.
func join(base, rel string) string {
	switch {
	case filepath.IsAbs(rel) || filepath.VolumeName(rel) != "":
		return rel
	case rel != "" && os.IsPathSeparator(rel[0]):
		return filepath.VolumeName(base) + rel
	case base == "":
		return rel
	case os.IsPathSeparator(base[len(base)-1]):
		return base + rel
	}
	return base + string(os.PathSeparator) + rel
}

func envPath(name string) (string, error) {
	v, ok := os.LookupEnv(name)
	if !ok || !filepath.IsAbs(v) {
		return "", fmt.Errorf("%s is not set to an absolute path", name)
	}
	return v, nil
}

// UserHome is the user's home folder.
func UserHome() (string, error) {
	if onWindows {
		return envPath("USERPROFILE")
	}
	return envPath("HOME")
}

// System32 is a program or folder in the Windows system folder.
func System32(name string) (string, error) {
	root, err := envPath("SystemRoot")
	if err != nil {
		return "", err
	}
	return join(join(root, "System32"), name), nil
}

// Expand replaces a leading `~` with the home folder.
func Expand(text string) (string, error) {
	if text == "~" {
		return UserHome()
	}
	for _, prefix := range []string{"~/", "~\\"} {
		if rest, ok := strings.CutPrefix(text, prefix); ok {
			home, err := UserHome()
			if err != nil {
				return "", err
			}
			return join(home, rest), nil
		}
	}
	return text, nil
}

// Under is relative inside base. A journey's path that is rooted or holds `..` is refused alike on every system.
func Under(base, relative string) (string, error) {
	escapes := filepath.IsAbs(relative) || filepath.VolumeName(relative) != "" ||
		strings.HasPrefix(relative, "/") || strings.HasPrefix(relative, "\\")
	for _, part := range strings.FieldsFunc(relative, func(r rune) bool { return r == '/' || r == '\\' }) {
		if part == ".." {
			escapes = true
		}
	}
	if escapes {
		return "", fmt.Errorf("`%s` must be a relative path with no `..`", relative)
	}
	return join(base, relative), nil
}

func isFile(path string) bool {
	info, err := os.Stat(path)
	return err == nil && info.Mode().IsRegular()
}

func exists(path string) bool {
	_, err := os.Stat(path)
	return err == nil
}

// InstallDir is where the app is installed.
func (pr *Product) InstallDir() (string, error) {
	if onWindows {
		local, err := envPath("LOCALAPPDATA")
		if err != nil {
			return "", err
		}
		return join(join(local, "Programs"), pr.Name), nil
	}
	return "/Applications/" + pr.Name + ".app", nil
}

// HelpersDir is the folder of the installed helpers.
func (pr *Product) HelpersDir() (string, error) {
	install, err := pr.InstallDir()
	if err != nil {
		return "", err
	}
	if onWindows {
		return join(install, "Helpers"), nil
	}
	return join(join(install, "Contents"), "Helpers"), nil
}

// Helper is an installed helper program, which must be there.
func (pr *Product) Helper(name string) (string, error) {
	file := name
	if onWindows {
		file = name + ".exe"
	}
	dir, err := pr.HelpersDir()
	if err != nil {
		return "", err
	}
	path := join(dir, file)
	if !isFile(path) {
		return "", fmt.Errorf("the installed helper is not at %s", path)
	}
	return path, nil
}

// DataHome is the app's data folder.
func (pr *Product) DataHome() (string, error) {
	if onWindows {
		local, err := envPath("LOCALAPPDATA")
		if err != nil {
			return "", err
		}
		return join(join(local, pr.Vendor), pr.Name), nil
	}
	home, err := UserHome()
	if err != nil {
		return "", err
	}
	return join(join(join(join(home, "Library"), "Application Support"), pr.Vendor), pr.Name), nil
}

func (pr *Product) installed(name string) (string, error) {
	if strings.HasSuffix(name, ".app") {
		if onWindows {
			return "", fmt.Errorf("%s is a macOS bundle", name)
		}
		install, err := pr.InstallDir()
		if err != nil {
			return "", err
		}
		return join(filepath.Dir(install), name), nil
	}
	file := name
	if onWindows && !strings.Contains(name, ".") {
		file = name + ".exe"
	}
	helpers, err := pr.HelpersDir()
	if err != nil {
		return "", err
	}
	install, err := pr.InstallDir()
	if err != nil {
		return "", err
	}
	for _, dir := range []string{helpers, install} {
		if path := join(dir, file); exists(path) {
			return path, nil
		}
	}
	return "", fmt.Errorf("`installed:%s` is not in the install folders", name)
}

// RootDir is the folder a step names with `root`: the data root or `install`.
func (pr *Product) RootDir(name string) (string, error) {
	switch name {
	case "install":
		return pr.InstallDir()
	case pr.DataRoot:
		return pr.DataHome()
	}
	return "", fmt.Errorf("`root` must be %s or install, got `%s`", pr.DataRoot, name)
}

// Resolve is the step's `path`: under `root` when named, `installed:<name>`, or a path with `~` expanded.
func (pr *Product) Resolve(p Params) (string, error) {
	path, err := ReqStr(p, "path")
	if err != nil {
		return "", err
	}
	if root, ok := StrOf(p, "root"); ok {
		base, err := pr.RootDir(root)
		if err != nil {
			return "", err
		}
		return Under(base, path)
	}
	if name, ok := strings.CutPrefix(path, "installed:"); ok {
		return pr.installed(name)
	}
	return Expand(path)
}
