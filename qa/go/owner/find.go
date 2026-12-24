package owner

// Where a journey finds its app's source, right-ctl and the app's own built program.

import (
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
)

// FolderAbove is the folder that holds marker, a relative path with forward slashes such as "app/rightkit-qa.toml",
// looked for from the working directory upwards: for that marker it is the "app" folder.
func FolderAbove(marker string) (string, error) {
	dir, err := os.Getwd()
	if err != nil {
		return "", errf("%v", err)
	}
	for {
		found := filepath.Join(dir, filepath.FromSlash(marker))
		if _, err := os.Stat(found); err == nil {
			return filepath.Dir(found), nil
		}
		parent := filepath.Dir(dir)
		if parent == dir {
			return "", errf("%s is not above the working directory", marker)
		}
		dir = parent
	}
}

// RightCtlExecutable is right-ctl as an absolute path: what envKey names, else the one on PATH.
func RightCtlExecutable(envKey string) (string, error) {
	path := os.Getenv(envKey)
	if path == "" {
		found, err := exec.LookPath("right-ctl")
		if err != nil {
			return "", errf("set %s: %v", envKey, err)
		}
		path = found
	}
	absolute, err := filepath.Abs(path)
	if err != nil {
		return "", errf("%v", err)
	}
	return absolute, nil
}

// BuiltProgram is the app program name of root's own build: what envKey names, else root/target/debug or release,
// with ".exe" added on Windows.
func BuiltProgram(root, envKey, name string) (string, error) {
	if path := os.Getenv(envKey); path != "" {
		return path, nil
	}
	if runtime.GOOS == "windows" {
		name += ".exe"
	}
	for _, profile := range []string{"debug", "release"} {
		if path := filepath.Join(root, "target", profile, name); isRegularFile(path) {
			return path, nil
		}
	}
	return "", errf("no %s under %s: build it or set %s", name, filepath.Join(root, "target"), envKey)
}
