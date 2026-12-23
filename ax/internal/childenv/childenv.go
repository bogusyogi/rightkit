// Package childenv builds the environment an audited process starts with.
// The process running right-ax often holds registry and GitHub tokens; an
// audited server, CLI, adapter or verifier gets none of them. It receives the
// variables a program needs to start, a fresh empty home directory, and the
// names its manifest asks for.
package childenv

import (
	"os"
	"path/filepath"
	"runtime"
	"strings"
)

var startNames = map[string]bool{
	"PATH": true, "PATHEXT": true, "SYSTEMROOT": true, "SYSTEMDRIVE": true, "WINDIR": true, "COMSPEC": true,
	"PROCESSOR_ARCHITECTURE": true, "NUMBER_OF_PROCESSORS": true,
	"TMPDIR": true, "TEMP": true, "TMP": true, "LANG": true, "LANGUAGE": true, "TZ": true,
}

// Isolated is one child environment and the temporary home that backs it.
type Isolated struct {
	Env  []string
	Home string
}

// Cleanup removes the temporary home. A leftover directory is harmless.
func (i *Isolated) Cleanup() {
	if i != nil && i.Home != "" {
		_ = os.RemoveAll(i.Home)
	}
}

// New returns an isolated environment. passNames are copied from the current
// process when set, after the home is replaced, so naming HOME keeps the real one.
func New(passNames []string) (*Isolated, error) {
	home, err := os.MkdirTemp("", "right-ax-home-")
	if err != nil {
		return nil, err
	}
	values := map[string]string{}
	for _, entry := range os.Environ() {
		name, value, ok := strings.Cut(entry, "=")
		if !ok || name == "" {
			continue
		}
		upper := strings.ToUpper(name)
		if startNames[upper] || strings.HasPrefix(upper, "LC_") {
			values[name] = value
		}
	}
	values["HOME"] = home
	if runtime.GOOS == "windows" {
		roaming := filepath.Join(home, "AppData", "Roaming")
		local := filepath.Join(home, "AppData", "Local")
		for _, dir := range []string{roaming, local} {
			if err := os.MkdirAll(dir, 0o700); err != nil {
				_ = os.RemoveAll(home)
				return nil, err
			}
		}
		values["USERPROFILE"] = home
		values["APPDATA"] = roaming
		values["LOCALAPPDATA"] = local
	}
	for _, name := range passNames {
		if value, ok := os.LookupEnv(name); ok {
			values[name] = value
		}
	}
	env := make([]string, 0, len(values))
	for name, value := range values {
		env = append(env, name+"="+value)
	}
	return &Isolated{Env: env, Home: home}, nil
}
