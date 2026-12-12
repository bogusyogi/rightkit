// Command rightkit is the one program an application uses to build through
// RustRight's gate and to release what the gate built.
//
//	rightkit sync [--check] [path]       write (or compare) gate.json, rust-toolchain.toml and the CI workflow
//	rightkit check   [path] [options]    Class A only
//	rightkit compile [path] [options]    Class A, then the local compile and tests
//	rightkit ci      [path] [options]    those, then the public repository's CI is started
//	rightkit package [path] [options]    to the package stage, and verify what the gate stored
//	rightkit release [path] [options]    package, verify, admit and publish
//	rightkit doctor                      this machine: the gate, the floor, RightKit's policy
//	rightkit version
//
// Run by the gate, never by hand:
//
//	rightkit <gate-standard> floor       the machine's standard check (floor.json)
//	rightkit step stage-sidecars|collect a package step's helpers
//
// At install:
//
//	rightkit floor-pin <gate-standard>   print the floor.json that pins this program and that check
//
// Options: --commit SHA, --workspace ID (repeatable), --one-shot (hosted CI and private cloud builders),
// --json, --timeout S. Exit codes are the gate's: 0 pass, 1 failed, 2 bad request, 3 the gate is down, 4 timed out.
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"

	"rightkit/internal/door"
	"rightkit/internal/generate"
	"rightkit/internal/policy"
	"rightkit/internal/release"
	"rightkit/internal/spec"
)

// version is set when RightKit is built: go build -ldflags "-X main.version=1.2.3".
var version = "0.0.0-dev"

type flags struct {
	path       string
	commit     string
	workspaces []string
	oneShot    bool
	asJSON     bool
	check      bool
	timeout    int
}

var refusedFlags = map[string]string{
	"--unit":                "per-crate --unit is retired; pass --workspace <id> instead",
	"--units-file":          "per-unit --units-file is retired; pass --workspace <id> instead",
	"--no-broker":           "the RustRight gate has no broker exception",
	"--all-units-exception": "the RustRight gate checks the whole repository",
	"--worktree":            "the gate builds a commit, never a working folder",
}

func parse(args []string) (flags, error) {
	f := flags{path: "."}
	for i := 0; i < len(args); i++ {
		a := args[i]
		name, eqVal, hasEq := strings.Cut(a, "=")
		if why, bad := refusedFlags[name]; bad {
			return f, fmt.Errorf("%s is refused: %s", name, why)
		}
		value := func() (string, error) {
			if hasEq {
				if eqVal == "" || strings.HasPrefix(eqVal, "-") {
					return "", fmt.Errorf("%s needs a non-empty value", name)
				}
				return eqVal, nil
			}
			if i+1 >= len(args) || args[i+1] == "" || strings.HasPrefix(args[i+1], "-") {
				return "", fmt.Errorf("%s needs a non-empty value", name)
			}
			i++
			return args[i], nil
		}
		var err error
		switch name {
		case "--commit":
			f.commit, err = value()
		case "--repo":
			f.path, err = value()
		case "--workspace":
			var ws string
			ws, err = value()
			f.workspaces = append(f.workspaces, ws)
		case "--timeout":
			var s string
			if s, err = value(); err == nil {
				f.timeout, err = strconv.Atoi(s)
			}
		case "--one-shot":
			f.oneShot = true
		case "--json":
			f.asJSON = true
		case "--check":
			f.check = true
		default:
			if strings.HasPrefix(a, "--") {
				return f, fmt.Errorf("unknown option %s", a)
			}
			f.path = a
		}
		if err != nil {
			return f, err
		}
	}
	return f, nil
}

// normalizeDoorArgs translates drop-in `rightkit-gate --to check|compile|ci ...` calls (in any argument
// position) into canonical `check|compile|ci ...` while enforcing G17 (strictly three door stages).
func normalizeDoorArgs(args []string) ([]string, error) {
	if len(args) == 0 {
		return args, nil
	}
	// If args already starts with a known subcommand, do not rewrite unless `--to` is smuggled behind it.
	for i := 0; i < len(args); i++ {
		a := args[i]
		if a != "--to" && !strings.HasPrefix(a, "--to=") {
			continue
		}
		if i > 0 && !strings.HasPrefix(args[0], "-") {
			return nil, fmt.Errorf("subcommand %q cannot be combined with --to", args[0])
		}
		var stage string
		var rest []string
		rest = append(rest, args[:i]...)
		if strings.HasPrefix(a, "--to=") {
			stage = strings.TrimPrefix(a, "--to=")
			rest = append(rest, args[i+1:]...)
		} else {
			if i+1 >= len(args) {
				return nil, fmt.Errorf("--to needs one of: check, compile, ci")
			}
			stage = args[i+1]
			rest = append(rest, args[i+2:]...)
		}
		switch stage {
		case "check", "compile", "ci":
			return append([]string{stage}, rest...), nil
		default:
			return nil, fmt.Errorf("unsupported stage --to %s (G17 allows only check, compile, or ci; packaging runs via `rightkit package` / `rightkit release`)", stage)
		}
	}
	return args, nil
}

func fail(code int, format string, args ...any) int {
	fmt.Fprintf(os.Stderr, "rightkit: "+format+"\n", args...)
	return code
}

func printJSON(v any) {
	raw, _ := json.MarshalIndent(v, "", "  ")
	fmt.Println(string(raw))
}

var pinRe = regexp.MustCompile(`"rightkit"\s*:\s*"[^"]*"`)

// sync writes the generated files, and records in rightkit.json which RightKit wrote them: the version a CI run
// builds. The record moves only when a generated file changes, so a RightKit release that changes nothing for an
// application leaves the application's commit alone.
func sync(f flags, pol policy.Policy) int {
	root, err := spec.FindRoot(f.path)
	if err != nil {
		return fail(door.ExitUsage, "%v", err)
	}
	s, err := spec.Load(root)
	if err != nil {
		return fail(door.ExitUsage, "%v", err)
	}
	if f.check {
		drift, err := generate.Check(root, s, pol)
		if err != nil {
			return fail(door.ExitUsage, "%v", err)
		}
		for _, line := range drift {
			fmt.Println(line)
		}
		if len(drift) > 0 {
			return door.ExitFailed
		}
		fmt.Println("in sync: the generated files are what rightkit.json and RightKit " + version + " give")
		return door.ExitOK
	}
	if strings.Contains(version, "dev") {
		return fail(door.ExitUsage, "this rightkit was built without a version (-ldflags \"-X main.version=...\"): it can check, and it does not write the files a CI run would then build a nameless RightKit for")
	}
	changed, err := generate.Write(root, s, pol)
	if err != nil {
		return fail(door.ExitUsage, "%v", err)
	}
	if len(changed) > 0 || s.RightKit == "" {
		path := filepath.Join(root, spec.File)
		raw, _ := os.ReadFile(path)
		text, pin := string(raw), `"rightkit": "`+version+`"`
		if pinRe.MatchString(text) {
			text = pinRe.ReplaceAllString(text, pin)
		} else {
			text = strings.Replace(text, "{", "{\n  "+pin+",", 1)
		}
		if text != string(raw) {
			if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
				return fail(door.ExitUsage, "%v", err)
			}
			changed = append(changed, spec.File)
		}
	}
	if len(changed) == 0 {
		fmt.Println("in sync: nothing to write")
		return door.ExitOK
	}
	fmt.Println("wrote: " + strings.Join(changed, ", "))
	fmt.Println("Commit them. The machine's standard check (Class A) then judges the commit: `rightkit check`.")
	return door.ExitOK
}

func doctor(pol policy.Policy) int {
	problems := 0
	say := func(ok bool, format string, args ...any) {
		if !ok {
			problems++
		}
		fmt.Printf(map[bool]string{true: "ok       ", false: "PROBLEM  "}[ok]+format+"\n", args...)
	}
	fmt.Printf("rightkit %s, policy %d: Rust %s, gate %s\n", version, pol.Policy, pol.Rust.Toolchain, pol.Gate.Commit[:12])
	out, err := exec.Command("gate", "version").Output()
	said := strings.TrimSpace(string(out))
	say(err == nil, "the gate answers: %s", said)
	if err == nil {
		say(strings.Contains(said, pol.Gate.Commit) && !strings.Contains(said, "not committed"),
			"the installed gate is the commit RightKit's CI builds (%s)", pol.Gate.Commit[:12])
	}
	home := os.Getenv("GATE_HOME")
	if home == "" {
		user, _ := os.UserHomeDir()
		home = filepath.Join(user, ".simple-gate")
	}
	var floor struct {
		Cmd    []string `json:"cmd"`
		Sha256 []string `json:"sha256"`
	}
	raw, err := os.ReadFile(filepath.Join(home, "floor.json"))
	if err == nil {
		err = json.Unmarshal(raw, &floor)
	}
	pinned := err == nil && len(floor.Cmd) == 3 && len(floor.Sha256) == 2 && floor.Cmd[2] == "floor"
	say(pinned, "the machine's floor is RightKit and the app standard's check (%s)", filepath.Join(home, "floor.json"))
	if pinned {
		self, _ := os.Executable()
		self, _ = filepath.EvalSymlinks(self)
		sum, _, _ := release.Sha256File(self)
		say(sum == floor.Sha256[0], "the floor's RightKit is this program (%s)", floor.Cmd[0])
		sum, _, err = release.Sha256File(floor.Cmd[1])
		say(err == nil && sum == floor.Sha256[1], "the floor's standard check is the pinned one (%s)", floor.Cmd[1])
	}
	if problems > 0 {
		return door.ExitFailed
	}
	return door.ExitOK
}

func run(args []string) int {
	pol := policy.Default()
	if len(args) == 2 && args[1] == "floor" { // as floor.json runs it: rightkit <gate-standard> floor
		return release.Floor(".", args[0], pol, os.Stdout)
	}
	if len(args) == 0 {
		return fail(door.ExitUsage, "usage: rightkit sync|check|compile|ci|package|release|doctor|version (or `rightkit-gate --to check|compile|ci`)")
	}
	var normErr error
	if args, normErr = normalizeDoorArgs(args); normErr != nil {
		return fail(door.ExitUsage, "%v", normErr)
	}
	switch cmd, rest := args[0], args[1:]; cmd {
	case "version", "--version":
		fmt.Printf("rightkit %s (policy %d)\n", version, pol.Policy)
		return door.ExitOK
	case "doctor":
		return doctor(pol)
	case "floor-pin":
		self, err := os.Executable()
		if err != nil || len(rest) != 1 {
			return fail(door.ExitUsage, "usage: rightkit floor-pin <gate-standard>")
		}
		raw, err := release.FloorPin(self, rest[0])
		if err != nil {
			return fail(door.ExitUsage, "%v", err)
		}
		os.Stdout.Write(raw)
		return door.ExitOK
	case "floor": // by hand: rightkit floor [gate-standard]
		standard := "gate-standard"
		if len(rest) == 1 {
			standard = rest[0]
		}
		return release.Floor(".", standard, pol, os.Stdout)
	case "step":
		var err error
		switch strings.Join(rest, " ") {
		case "stage-sidecars":
			err = release.StageSidecars(os.Stdout)
		case "collect":
			err = release.Collect(os.Stdout)
		default:
			return fail(door.ExitUsage, "usage: rightkit step stage-sidecars|collect")
		}
		if err != nil {
			return fail(door.ExitFailed, "%v", err)
		}
		return door.ExitOK
	case "sync", "check", "compile", "ci", "package", "release":
		f, err := parse(rest)
		if err != nil {
			return fail(door.ExitUsage, "%v", err)
		}
		if cmd == "sync" {
			return sync(f, pol)
		}
		root, err := spec.FindRoot(f.path)
		if err != nil {
			return fail(door.ExitUsage, "%v", err)
		}
		if cmd == "package" || cmd == "release" {
			rep, code := release.Run(release.Options{Root: root, Commit: f.commit, Publish: cmd == "release", OneShot: f.oneShot,
				Out: os.Stderr, Err: os.Stderr}, pol)
			if f.asJSON {
				printJSON(rep)
			} else {
				for _, p := range rep.Packages {
					fmt.Printf("package %s: %d file(s), verified against the gate's record, in %s (found by %s)\n", p.Workspace, len(p.Manifest.Files), p.Dir, p.LocatedBy)
				}
				switch rep.Status {
				case "published":
					fmt.Printf("PUBLISHED %s for %s to %s: every file was read back and matches what the gate stored\n", rep.Version, release.System(), rep.Where)
				case "already-published":
					fmt.Printf("ALREADY PUBLISHED %s for %s at %s, with these same files: nothing was uploaded\n", rep.Version, release.System(), rep.Where)
				case "packaged":
					fmt.Println("PACKAGED: nothing was published (`rightkit release` publishes)")
				default:
					fmt.Printf("REFUSED: %s\n", rep.Reason)
				}
			}
			return code
		}
		if cmd == "ci" {
			sha, err := door.Head(root, f.commit)
			if err != nil {
				return fail(door.ExitUsage, "%v", err)
			}
			if s, err := spec.LoadCommit(root, sha); err != nil {
				return fail(door.ExitUsage, "%v", err)
			} else if _, _, _, on := generate.CIFor(s, pol); !on {
				return fail(door.ExitUsage, "this repository is private: it is built on the owner's machines or an approved private builder, and has no CI command. Use `rightkit compile`")
			}
		}
		res, code := door.Run(door.Options{Root: root, Commit: f.commit, To: cmd, OneShot: f.oneShot, Workspaces: f.workspaces, TimeoutS: f.timeout, Err: os.Stderr})
		if f.asJSON {
			printJSON(res)
		} else {
			door.Print(os.Stdout, res)
		}
		return code
	}
	return fail(door.ExitUsage, "unknown command %q", args[0])
}

func main() { os.Exit(run(os.Args[1:])) }
