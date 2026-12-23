package owner

// The app's real data folder, for state a journey cannot see in the window (config.rs real_data_dir,
// real_data_subdir, read_real_data_file; snapshot.rs app_data_dir). The folder is covered by the snapshot.

import (
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"strings"
)

// RealDataDir is QaConfig::real_data_subdir: the app's data folder as [snapshot] names it, or its sub folder when that
// folder exists. sub "" is the data folder itself. The account's folders come from the operating system, never the
// environment.
func (c QaConfig) RealDataDir(sub string) (string, error) {
	cfg, err := c.RequireSnapshot()
	if err != nil {
		return "", err
	}
	dir, err := appDataDir(cfg, snapAccountFolders)
	if err != nil {
		return "", err
	}
	return subdirOrSelf(dir, sub), nil
}

// ReadRealDataFile is QaConfig::read_real_data_file: the text of name in RealDataDir(sub). present is false only when
// the file does not exist; every other failure is an error.
func (c QaConfig) ReadRealDataFile(sub, name string) (text string, present bool, err error) {
	dir, err := c.RealDataDir(sub)
	if err != nil {
		return "", false, err
	}
	return readIfPresent(filepath.Join(dir, name))
}

// LiveDataRoot is LiveAppConfig::live_data_root: the installed app's local data folder, named DataAppName with no
// organisation folder. On Windows that is under Local, not the Roaming folder RealDataDir names.
func (c LiveAppConfig) LiveDataRoot() (string, error) {
	f, err := snapAccountFolders()
	if err != nil {
		return "", err
	}
	dirs, err := layoutAppDirs(runtime.GOOS, f, c.DataAppName, true)
	if err != nil {
		return "", err
	}
	return dirs.Local, nil
}

func appDataDir(cfg SnapshotConfig, folders func() (snapFolders, error)) (string, error) {
	if strings.TrimSpace(cfg.AppName) != "" {
		f, err := folders()
		if err != nil {
			return "", err
		}
		dirs, err := layoutAppDirs(runtime.GOOS, f, cfg.AppName, cfg.Flat)
		if err != nil {
			return "", err
		}
		return dirs.Data, nil
	}
	if len(cfg.ExtraPaths) == 0 {
		return "", errf("[snapshot] names no data folder")
	}
	raw := cfg.ExtraPaths[0]
	home := ""
	if strings.HasPrefix(raw, "~/") || strings.HasPrefix(raw, `~\`) {
		f, err := folders()
		if err != nil {
			return "", err
		}
		home = f.Home
	}
	path, _, err := snapExtraEntry(raw, home)
	return path, err
}

func subdirOrSelf(dir, sub string) string {
	nested := filepath.Join(dir, sub)
	if info, err := os.Stat(nested); err == nil && info.IsDir() {
		return nested
	}
	return dir
}

func readIfPresent(path string) (string, bool, error) {
	text, err := os.ReadFile(path)
	if errors.Is(err, fs.ErrNotExist) {
		return "", false, nil
	}
	if err != nil {
		return "", false, errf("read %s: %v", path, err)
	}
	return string(text), true, nil
}
