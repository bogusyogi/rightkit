package owner

// The app's real data folder: its name only. Nothing here reads it.

import "runtime"

// RealDataDir refuses: a journey reads the folder of its own private session.
func (c QaConfig) RealDataDir(string) (string, error) { return "", errOwnerData }

// ReadRealDataFile refuses, as RealDataDir does.
func (c QaConfig) ReadRealDataFile(_, _ string) (text string, present bool, err error) {
	return "", false, errOwnerData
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
