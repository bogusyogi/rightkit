// Command rightkit-sign is the suite's sealed signing program.
//
// It signs an application's packaged files, and it is the only thing that
// does. A package step names it by absolute path and SHA-256 ("signs" in the
// generated gate.json, from RightKit's policy), so the gate starts it without
// a shell, checks its digest first, and gives signing authority to this
// process alone: nothing the repository starts can sign.
//
// It asks the gate whether it may sign (`gate authorize --operation sign`),
// and does nothing if the gate says no. What it then runs for each file is
// the machine's, not the repository's: signing.json beside this program,
//
//	{"<app>": {"<system>": [["signtool", "sign", "/sha1", "<thumbprint>", "/fd", "sha256", "{file}"]]}}
//
// installed with it where only an administrator can write. No identity, key
// or secret is in a repository, in a step's environment or in a cache key.
// It is not part of an ordinary build: only a workspace whose rightkit.json
// says "sign": true has the step, and only the package stage reaches it.
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"sort"
	"strings"

	"rightkit/internal/release"
	"rightkit/internal/spec"
)

func die(format string, args ...any) {
	fmt.Fprintf(os.Stderr, "rightkit-sign: "+format+"\n", args...)
	os.Exit(1)
}

func main() {
	self, err := os.Executable()
	if err == nil {
		self, err = filepath.EvalSymlinks(self)
	}
	if err != nil {
		die("cannot resolve sealed signer path: %v", err)
	}
	here := filepath.Dir(self)
	gate := filepath.Join(here, "gate")
	if runtime.GOOS == "windows" {
		gate += ".exe"
	}
	if _, err := os.Stat(gate); err != nil {
		die("gate binary not found beside sealed signer at %s (refusing PATH lookup)", gate)
	}
	out, _ := exec.Command(gate, "authorize", "--operation", "sign").Output()
	var answer struct {
		Allowed   bool   `json:"allowed"`
		Reason    string `json:"reason"`
		Workspace string `json:"workspace"`
	}
	if json.Unmarshal(out, &answer) != nil || !answer.Allowed {
		die("the gate does not allow this process to sign: %s", answer.Reason)
	}
	root, err := spec.FindRoot(".")
	if err != nil {
		die("%v", err)
	}
	s, err := spec.Load(root)
	if err != nil {
		die("%v", err)
	}
	w := s.Workspace(answer.Workspace)
	if w == nil || w.Package == nil || !w.Package.Sign {
		die("workspace %q of rightkit.json does not ask for its package to be signed", answer.Workspace)
	}
	var config map[string]map[string][][]string
	raw, err := os.ReadFile(filepath.Join(here, "signing.json"))
	if err == nil {
		err = json.Unmarshal(raw, &config)
	}
	commands := config[s.App][release.System()]
	if err != nil || len(commands) == 0 {
		die("this machine has no signing commands for %s on %s (signing.json beside this program): %v", s.App, release.System(), err)
	}
	target := os.Getenv("GATE_TARGET_DIR")
	if target == "" || !filepath.IsAbs(target) {
		die("GATE_TARGET_DIR must be set to an absolute path")
	}
	cleanTarget, err := filepath.EvalSymlinks(target)
	if err != nil {
		die("cannot resolve GATE_TARGET_DIR %s: %v", target, err)
	}
	var files []string
	for _, pattern := range w.Package.Artifacts[release.System()] {
		matches, _ := filepath.Glob(filepath.Join(cleanTarget, filepath.FromSlash(pattern)))
		if len(matches) == 0 {
			die("artifact pattern %q matches nothing to sign", pattern)
		}
		for _, m := range matches {
			resolved, err := filepath.EvalSymlinks(m)
			if err != nil {
				die("cannot resolve artifact %s: %v", m, err)
			}
			rel, err := filepath.Rel(cleanTarget, resolved)
			if err != nil || rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) || filepath.IsAbs(rel) {
				die("artifact %s escapes GATE_TARGET_DIR %s", resolved, cleanTarget)
			}
			files = append(files, resolved)
		}
	}
	sort.Strings(files)
	for _, file := range files {
		for _, words := range commands {
			if len(words) == 0 || !filepath.IsAbs(words[0]) {
				die("signing.json command must start with an absolute executable path (got %v)", words)
			}
			args := make([]string, len(words))
			for i, word := range words {
				args[i] = strings.ReplaceAll(word, "{file}", file)
			}
			cmd := exec.Command(args[0], args[1:]...)
			cmd.Stdout, cmd.Stderr = os.Stdout, os.Stderr
			if err := cmd.Run(); err != nil {
				die("%s: %v", strings.Join(args, " "), err)
			}
		}
		fmt.Printf("signed %s\n", file)
	}
}
