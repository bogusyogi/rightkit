package release

import (
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"

	"rightkit/internal/generate"
	"rightkit/internal/policy"
	"rightkit/internal/spec"
)

// Floor is the standard check a machine pins (floor.json in the gate's home), which the gate runs in Class A over
// every commit, before anything compiles, and which no step list can leave out or change:
//
//	{"cmd": ["<rightkit>", "<gate-standard>", "floor"], "sha256": ["<of rightkit>", "<of gate-standard>"]}
//
// It is two programs, each with one job. RustRight's gate-standard judges the application against the app
// standard; RightKit adds nothing to that and repeats none of it. RightKit then holds the commit's generated files
// (gate.json, rust-toolchain.toml, the CI workflow) to what its rightkit.json and this RightKit's policy give, byte
// for byte. A repository with no rightkit.json is not a RightKit application: it is held to the standard only, and
// RightKit will not package or release it.
func Floor(root, gateStandard string, pol policy.Policy, out io.Writer) int {
	failed := false
	cmd := exec.Command(gateStandard, root)
	cmd.Stdout, cmd.Stderr = out, out
	if err := cmd.Run(); err != nil {
		failed = true
		if _, isExit := err.(*exec.ExitError); !isExit {
			fmt.Fprintf(out, "RK9 the app standard's check could not be started (%s): %v\n", gateStandard, err)
		}
	}
	if _, err := os.Stat(filepath.Join(root, spec.File)); os.IsNotExist(err) {
		fmt.Fprintln(out, "rightkit: no rightkit.json: not a RightKit application; only the app standard was checked")
		return exit(failed)
	}
	s, err := spec.Load(root)
	if err != nil {
		fmt.Fprintf(out, "RK1 %v\n", err)
		return 1
	}
	drift, err := generate.Check(root, s, pol)
	if err != nil {
		fmt.Fprintf(out, "RK1 %v\n", err)
		return 1
	}
	for _, line := range append(drift, consistency(root, s)...) {
		failed = true
		fmt.Fprintln(out, "RK2 "+line)
	}
	if !failed {
		fmt.Fprintln(out, "rightkit: the generated files are what rightkit.json gives")
	}
	return exit(failed)
}

func exit(failed bool) int {
	if failed {
		return 1
	}
	return 0
}

// consistency holds rightkit.json to the application's own files where the generated steps depend on them. These
// are not rules of the app standard: they are what the generator assumed when it wrote the steps.
func consistency(root string, s *spec.Spec) []string {
	var out []string
	for i := range s.Workspaces {
		w := &s.Workspaces[i]
		if w.Kind != "tauri" {
			continue
		}
		confPath := filepath.ToSlash(filepath.Join(w.Folder(), w.TauriFolder(), "tauri.conf.json"))
		var conf struct {
			Build struct {
				FrontendDist       string `json:"frontendDist"`
				BeforeBuildCommand any    `json:"beforeBuildCommand"`
			} `json:"build"`
			Bundle struct {
				ExternalBin []string `json:"externalBin"`
			} `json:"bundle"`
		}
		raw, err := os.ReadFile(filepath.Join(root, filepath.FromSlash(confPath)))
		if err == nil {
			err = json.Unmarshal(raw, &conf)
		}
		if err != nil {
			out = append(out, fmt.Sprintf("workspace %s: %s cannot be read: %v", w.ID, confPath, err))
			continue
		}
		// The frontend is made once, by the workspace's setup step, and kept while its sources do not change. A
		// beforeBuildCommand would build it a second time inside every bundle.
		if c := conf.Build.BeforeBuildCommand; c != nil && c != "" {
			out = append(out, fmt.Sprintf("workspace %s: %s has a build.beforeBuildCommand: the frontend is the setup step's output, built once; remove it", w.ID, confPath))
		}
		dist := "dist"
		if w.Frontend != nil && w.Frontend.Dist != "" {
			dist = w.Frontend.Dist
		}
		want := filepath.ToSlash(filepath.Join(w.Folder(), dist))
		have := filepath.ToSlash(filepath.Join(filepath.Dir(confPath), conf.Build.FrontendDist))
		if conf.Build.FrontendDist == "" || strings.Contains(conf.Build.FrontendDist, "://") || have != want {
			out = append(out, fmt.Sprintf("workspace %s: %s builds the frontend %q, and rightkit.json's setup makes %s", w.ID, confPath, conf.Build.FrontendDist, want))
		}
		named := map[string]bool{}
		for _, e := range conf.Bundle.ExternalBin {
			named[filepath.Base(filepath.FromSlash(e))] = true
		}
		for _, bin := range w.Sidecars {
			if !named[bin] {
				out = append(out, fmt.Sprintf("workspace %s: rightkit.json names the sidecar %s, and %s's bundle.externalBin does not", w.ID, bin, confPath))
			}
			delete(named, bin)
		}
		for bin := range named {
			out = append(out, fmt.Sprintf("workspace %s: %s bundles %s, and rightkit.json's 'sidecars' does not name it", w.ID, confPath, bin))
		}
	}
	return out
}

// FloorPin is the floor.json that pins this RightKit and that gate-standard as a machine's standard check.
func FloorPin(self, gateStandard string) ([]byte, error) {
	pin := struct {
		Cmd    []string `json:"cmd"`
		Sha256 []string `json:"sha256"`
	}{}
	for _, program := range []string{self, gateStandard} {
		abs, err := filepath.Abs(program)
		if err == nil {
			abs, err = filepath.EvalSymlinks(abs)
		}
		if err != nil {
			return nil, err
		}
		sum, _, err := Sha256File(abs)
		if err != nil {
			return nil, err
		}
		pin.Cmd, pin.Sha256 = append(pin.Cmd, abs), append(pin.Sha256, sum)
	}
	pin.Cmd = append(pin.Cmd, "floor")
	raw, err := json.MarshalIndent(pin, "", "  ")
	return append(raw, '\n'), err
}
