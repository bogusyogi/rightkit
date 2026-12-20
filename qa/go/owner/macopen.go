package owner

import (
	"path/filepath"
	"strconv"
	"strings"
)

// Pure parts of the macOS launch through `open` (owner_launch.rs spawn on macOS). They hold no
// macOS API, so they build and are tested on every host; launch_darwin.go runs them.

// bundleOf is owner_launch::bundle_of: the .app of <name>.app/Contents/MacOS/<exe>.
func bundleOf(binary string) (string, error) {
	macos := filepath.Dir(binary)
	contents := filepath.Dir(macos)
	bundle := filepath.Dir(contents)
	if filepath.Base(macos) == "MacOS" && filepath.Base(contents) == "Contents" && filepath.Ext(bundle) == ".app" &&
		macos != "." && contents != "." && bundle != "." {
		return bundle, nil
	}
	return "", errf("%s is not the executable of an app bundle (<name>.app/Contents/MacOS/<exe>)", binary)
}

// parsePsPids is pids_with_command_prefix over the output of `ps -ax -o pid=,command=`: the pids
// whose command (after leading blanks) starts with prefix. A row whose pid is not a number is an
// error, as in Rust; a row with no space is skipped.
func parsePsPids(out, prefix string) ([]uint32, error) {
	var pids []uint32
	for _, line := range strings.Split(out, "\n") {
		line = strings.TrimRight(strings.TrimLeft(line, " \t"), "\r")
		pid, cmd, ok := strings.Cut(line, " ")
		if !ok {
			continue
		}
		if strings.HasPrefix(strings.TrimLeft(cmd, " \t"), prefix) {
			n, err := strconv.ParseUint(strings.TrimSpace(pid), 10, 32)
			if err != nil {
				return nil, errf("invalid PID inventory row: %v", err)
			}
			pids = append(pids, uint32(n))
		}
	}
	return pids, nil
}

// openArgs is the argument list of the `open` command of a macOS launch: `-g -j -n` for a hidden
// launch (background, hidden, a new instance) else `-n`, one `--env K=V` per environment entry
// (the spec's, then the token-file variable), the log for stdout and stderr, then the bundle.
// Every key must pass EnvKeyAllowed with the macOS rules: its value shows in `open`'s arguments.
func openArgs(spec OwnerLaunch, tokenFile, logPath, bundle string) ([]string, error) {
	var args []string
	if spec.Hidden {
		args = append(args, "-g", "-j", "-n")
	} else {
		args = append(args, "-n")
	}
	env := append(append([]EnvPair(nil), spec.Env...), EnvPair{Key: EnvAuthFile, Value: tokenFile})
	for _, e := range env {
		if err := EnvKeyAllowed(e.Key, spec.EnvKeys, true); err != nil {
			return nil, err
		}
		args = append(args, "--env", e.Key+"="+e.Value)
	}
	args = append(args, "--stdout", logPath, "--stderr", logPath, bundle)
	return args, nil
}

// executableNameOK is the check resolve_bundle_executable makes of CFBundleExecutable: a plain
// file name.
func executableNameOK(name string) bool {
	return name != "" && name != "." && name != ".." && !strings.ContainsAny(name, "/\x00")
}
