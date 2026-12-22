package plugininstall

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"time"
)

// HostRunner runs one host CLI command. Production code uses the OS runner;
// tests inject a recorder so no real CLI or home directory is ever touched.
type HostRunner interface {
	Run(call HostCall) HostRunResult
}

// HostCall is one command. Dir is empty for the current folder; Env is the
// command's whole environment.
type HostCall struct {
	Argv []string
	Dir  string
	Env  []string
}

// HostRunResult is the observed outcome of one command.
type HostRunResult struct {
	Output   string
	ExitCode int
	Err      error
}

// HostEnv carries every external input of registration: paths, PATH lookup
// and command execution. Host configuration is read and written under Home,
// or under the folder ConfigRoots names for its top folder.
type HostEnv struct {
	Product     Product
	Home        string
	Current     string // stable installed payload root (marketplaces live here)
	PluginDir   string // defaults to the product's plugin folder in Current
	ConfigRoots map[string]string
	Progress    io.Writer
	LookPath    func(string) (string, error)
	Run         HostRunner
	Now         func() time.Time
	// LockFile keeps two confirmed runs of any product apart. Empty means no lock.
	LockFile string
}

// NewOSHostEnv builds the production environment.
func NewOSHostEnv(product Product, home, current string) HostEnv {
	return HostEnv{Product: product, Home: home, Current: current, ConfigRoots: ConfigRootsFromEnvironment(), Progress: ProgressWriter(os.Getenv, product.ProgressVariable, os.Stderr), LookPath: exec.LookPath, Run: osHostRunner{timeout: 3 * time.Minute}, Now: time.Now, LockFile: defaultLockFile()}
}

// ProgressWriter is stderr when it is a terminal or variable is set to 1.
func ProgressWriter(getenv func(string) string, variable string, stderr *os.File) io.Writer {
	if variable != "" && getenv(variable) == "1" {
		return stderr
	}
	if info, err := stderr.Stat(); err == nil && info.Mode()&os.ModeCharDevice != 0 {
		return stderr
	}
	return nil
}

var configRootVariables = map[string]string{".claude": "CLAUDE_CONFIG_DIR", ".codex": "CODEX_HOME"}

func ConfigRootsFromEnvironment() map[string]string {
	roots := map[string]string{}
	for top, name := range configRootVariables {
		if dir := strings.TrimSpace(os.Getenv(name)); dir != "" {
			roots[top] = dir
		}
	}
	return roots
}

func (env HostEnv) ConfigPath(rel string) string {
	slashed := filepath.ToSlash(rel)
	top, rest, _ := strings.Cut(slashed, "/")
	if dir := env.ConfigRoots[top]; dir != "" {
		return filepath.Join(dir, filepath.FromSlash(rest))
	}
	return hostPath(env.Home, rel)
}

type osHostRunner struct{ timeout time.Duration }

// commandEnviron makes a harness command use the folders this run reads: the
// profile it is for, and the home it was given when that is not the user's own.
func (env HostEnv) commandEnviron() []string {
	set := map[string]string{}
	for top, name := range configRootVariables {
		set[name] = env.ConfigRoots[top]
	}
	// Codex on Windows asks the system for the home folder, not the environment.
	set["CODEX_HOME"] = env.ConfigPath(".codex")
	if own, err := os.UserHomeDir(); err == nil && env.Home != "" && !hostSamePath(own, env.Home) {
		set["HOME"], set["USERPROFILE"] = env.Home, env.Home
	}
	var out []string
	for _, kv := range os.Environ() {
		name, _, _ := strings.Cut(kv, "=")
		if runtime.GOOS == "windows" {
			name = strings.ToUpper(name)
		}
		if _, replaced := set[name]; !replaced {
			out = append(out, kv)
		}
	}
	for name, value := range set {
		if value != "" {
			out = append(out, name+"="+value)
		}
	}
	return out
}

func (env HostEnv) run(dir string, argv []string) HostRunResult {
	return env.Run.Run(HostCall{Argv: argv, Dir: dir, Env: env.commandEnviron()})
}

func (r osHostRunner) Run(call HostCall) HostRunResult {
	argv := call.Argv
	if len(argv) == 0 {
		return HostRunResult{ExitCode: -1, Err: errors.New("empty command")}
	}
	ctx, cancel := context.WithTimeout(context.Background(), r.timeout)
	defer cancel()
	cmd := exec.CommandContext(ctx, argv[0], argv[1:]...)
	cmd.Dir, cmd.Env = call.Dir, call.Env
	var buf bytes.Buffer
	cmd.Stdout = &buf
	cmd.Stderr = &buf
	err := cmd.Run()
	res := HostRunResult{Output: buf.String()}
	if err != nil {
		res.Err = err
		res.ExitCode = -1
		var exit *exec.ExitError
		if errors.As(err, &exit) {
			res.ExitCode = exit.ExitCode()
		}
	}
	return res
}

func (e HostEnv) pluginDir() string {
	if e.PluginDir != "" {
		return e.PluginDir
	}
	if e.Current == "" {
		return ""
	}
	return filepath.Join(e.Current, e.Product.pluginFolder())
}

func (e HostEnv) now() time.Time {
	if e.Now != nil {
		return e.Now()
	}
	return time.Now()
}

// SourceVersion reads the version the installed payload declares.
func (e HostEnv) SourceVersion() string {
	if dir := e.pluginDir(); dir != "" {
		if v := manifestVersion(filepath.Join(dir, ".claude-plugin", "plugin.json")); v != "" {
			return v
		}
	}
	if e.Current != "" && e.Product.ReleaseFile != "" {
		raw, err := os.ReadFile(hostPath(e.Current, e.Product.ReleaseFile))
		if err == nil {
			var m struct {
				ReleaseVersion string `json:"releaseVersion"`
			}
			if json.Unmarshal(raw, &m) == nil {
				return m.ReleaseVersion
			}
		}
	}
	return ""
}

func manifestVersion(path string) string {
	raw, err := os.ReadFile(path)
	if err != nil {
		return ""
	}
	var m struct {
		Version string `json:"version"`
	}
	if json.Unmarshal(raw, &m) != nil {
		return ""
	}
	return m.Version
}

// hostPath joins a home-relative slash path.
func hostPath(home, rel string) string {
	return filepath.Join(home, filepath.FromSlash(rel))
}

// hostSamePath compares two filesystem paths the way the platform does,
// ignoring a Windows extended-length prefix and trailing separators.
func hostSamePath(a, b string) bool {
	a, b = hostCleanPath(a), hostCleanPath(b)
	if a == "" || b == "" {
		return false
	}
	if runtime.GOOS == "windows" {
		return strings.EqualFold(a, b)
	}
	return a == b
}

func hostCleanPath(p string) string {
	p = strings.TrimSpace(p)
	p = strings.TrimPrefix(p, `\\?\`)
	if p == "" {
		return ""
	}
	return filepath.Clean(p)
}

// expandHostArgv substitutes placeholders and checks none remains empty.
func expandHostArgv(argv []string, env HostEnv) ([]string, error) {
	repl := strings.NewReplacer("{current}", env.Current, "{plugin}", env.pluginDir(), "{home}", env.Home)
	out := make([]string, len(argv))
	for i, a := range argv {
		out[i] = repl.Replace(a)
		if out[i] == "" {
			return nil, fmt.Errorf("argument %d of %q expands to an empty path", i, argv[0])
		}
	}
	return out, nil
}
