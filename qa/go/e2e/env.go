package e2e

import (
	"os"
	"path/filepath"
	"strings"
	"unicode/utf8"
)

func EnvVar(name string) (string, bool) {
	v, ok := os.LookupEnv(name)
	if !ok || !utf8.ValidString(v) {
		return "", false
	}
	return v, true
}

func EnvNonEmpty(name string) (string, bool) {
	v, ok := EnvVar(name)
	if !ok || strings.TrimSpace(v) == "" {
		return "", false
	}
	return v, true
}

type EnvEntry struct {
	Key   string
	Value string
}

func IsolatedHomeEnv(home, author string) (set []EnvEntry, remove []string) {
	set = []EnvEntry{
		{"HOME", home},
		{"USERPROFILE", home},
		{"LOCALAPPDATA", filepath.Join(home, "AppData", "Local")},
		{"APPDATA", filepath.Join(home, "AppData", "Roaming")},
		{"GIT_AUTHOR_NAME", author},
		{"GIT_AUTHOR_EMAIL", author + "@localhost"},
		{"GIT_COMMITTER_NAME", author},
		{"GIT_COMMITTER_EMAIL", author + "@localhost"},
	}
	return set, []string{"XDG_DATA_HOME", "XDG_STATE_HOME"}
}
