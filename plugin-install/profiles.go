package plugininstall

import (
	"maps"
	"os"
	"path/filepath"
	"strings"
)

const (
	profileDepth = 4
	profileDirs  = 20000
)

// profileSkip are folders that hold no Claude Code profile. Reading some of them
// makes macOS ask the user for access.
var profileSkip = map[string]bool{
	"Library": true, "AppData": true, "Applications": true, "Desktop": true, "Documents": true, "Downloads": true,
	"Movies": true, "Music": true, "Pictures": true, "Public": true, "Videos": true, "node_modules": true,
	"backups": true, "cache": true, "plugins": true, "go": true,
}

// FindClaudeProfiles looks for Claude Code configuration folders under the home
// folder. One holds sessions or projects, and .claude.json with them or, for a
// .claude folder in a home folder, beside it. That file is what tells a profile
// from the .claude folder of a repository. The user's own default profile is "".
func FindClaudeProfiles(home string) []string {
	home = filepath.Clean(home)
	var found []string
	left := profileDirs
	var walk func(dir string, depth int)
	walk = func(dir string, depth int) {
		entries, err := os.ReadDir(dir)
		if err != nil {
			return
		}
		has := map[string]bool{}
		for _, e := range entries {
			has[e.Name()] = true
		}
		if dir != home && (has["sessions"] || has["projects"]) && (has[".claude.json"] || dir == filepath.Join(home, ".claude") || filepath.Base(dir) == ".claude" && regularProgram(filepath.Join(filepath.Dir(dir), ".claude.json"))) {
			if dir == filepath.Join(home, ".claude") {
				dir = ""
			}
			found = append(found, dir)
			if dir == "" {
				return
			}
		}
		if depth == 0 {
			return
		}
		for _, e := range entries {
			name := e.Name()
			if left--; left < 0 {
				return
			}
			hidden := strings.HasPrefix(name, ".") && name != ".claude" && !strings.HasPrefix(name, ".claude-")
			if e.IsDir() && !hidden && !profileSkip[name] {
				walk(filepath.Join(dir, name), depth-1)
			}
		}
	}
	walk(home, profileDepth)
	return found
}

// ProfileOperation is the result for one more Claude Code profile. Its status is
// also "missing", for a folder that is not there.
type ProfileOperation struct {
	Dir string `json:"dir"`
	HostOperation
}

// RunClaudeProfiles runs op for Claude Code in each configuration folder; "" is
// the default one. A profile that fails does not stop the others.
func RunClaudeProfiles(specs []HostSpec, env HostEnv, op string, confirm bool, dirs []string) []ProfileOperation {
	var out []ProfileOperation
	for _, dir := range dirs {
		own := env.forClaudeProfile(dir)
		one := ProfileOperation{Dir: dir}
		if !hostDirectory(own.ConfigPath(".claude")) {
			one.HostOperation = HostOperation{Operation: op, Confirmed: confirm, Status: "missing", Steps: []HostStep{}, Hosts: []HostStatus{}}
			out = append(out, one)
			continue
		}
		result, err := RunHostOperation(specs, own, op, HostOperationOptions{Only: []string{"claude-code"}, Confirm: confirm})
		if err != nil {
			result = HostOperation{Operation: op, Confirmed: confirm, Status: "failed", Problems: []string{err.Error()}, Steps: []HostStep{}, Hosts: []HostStatus{}}
		}
		one.HostOperation = result
		out = append(out, one)
	}
	return out
}

func (env HostEnv) forClaudeProfile(dir string) HostEnv {
	env.ConfigRoots = maps.Clone(env.ConfigRoots)
	if env.ConfigRoots == nil {
		env.ConfigRoots = map[string]string{}
	}
	env.ConfigRoots[".claude"] = dir
	return env
}
