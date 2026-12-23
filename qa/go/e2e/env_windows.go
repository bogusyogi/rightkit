package e2e

import (
	"os"
	"path/filepath"
)

func platformEnv(home string) map[string]string {
	env := map[string]string{
		"USERPROFILE":  home,
		"LOCALAPPDATA": filepath.Join(home, "AppData", "Local"),
		"APPDATA":      filepath.Join(home, "AppData", "Roaming"),
		"TEMP":         filepath.Join(home, "AppData", "Local", "Temp"),
		"TMP":          filepath.Join(home, "AppData", "Local", "Temp"),
	}
	for _, name := range []string{"LOCALAPPDATA", "APPDATA", "TEMP"} {
		os.MkdirAll(env[name], 0o755)
	}
	for _, name := range []string{"SystemRoot", "SystemDrive", "windir", "ComSpec", "PATHEXT", "ProgramData", "ProgramFiles", "ProgramFiles(x86)", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "USERNAME", "USERDOMAIN"} {
		if value := os.Getenv(name); value != "" {
			env[name] = value
		}
	}
	return env
}
