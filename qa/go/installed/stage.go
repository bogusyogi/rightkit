//go:build windows || linux || darwin

package installed

import (
	"context"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"sort"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/e2e"
)

type toolResult struct {
	code   int
	output string
}

// runTool runs a program to its end. A program that did not run or did not end
// by itself is an error; its exit code is not.
func runTool(program string, args ...string) (toolResult, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 120*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, program, args...)
	cmd.WaitDelay = 2 * time.Second
	out, err := cmd.CombinedOutput()
	result := toolResult{output: strings.TrimSpace(string(out))}
	var exit *exec.ExitError
	switch {
	case err == nil:
	case errors.As(err, &exit) && exit.Exited():
		result.code = exit.ExitCode()
	default:
		return result, fmt.Errorf("%s: %w", program, err)
	}
	return result, nil
}

// quarantineAnswer reads xattr's answer. Only its "no such attribute" means a
// file is free of quarantine; any other failure is an error.
func quarantineAnswer(result toolResult) (bool, error) {
	switch {
	case result.code == 0:
		return true, nil
	case strings.Contains(result.output, "No such xattr"):
		return false, nil
	}
	return false, fmt.Errorf("quarantine check failed (exit %d): %s", result.code, result.output)
}

// HasQuarantine reports macOS' quarantine mark on a file.
func HasQuarantine(path string) (bool, error) {
	if runtime.GOOS != "darwin" {
		return false, errors.New("the quarantine check is macOS only")
	}
	result, err := runTool("/usr/bin/xattr", "-p", "com.apple.quarantine", path)
	if err != nil {
		return false, err
	}
	return quarantineAnswer(result)
}

// CodesignVerify checks a file's code signature on macOS. The error carries what
// codesign said.
func CodesignVerify(path string) (string, error) {
	if runtime.GOOS != "darwin" {
		return "", errors.New("codesign is macOS only")
	}
	result, err := runTool("/usr/bin/codesign", "--verify", "--strict", "--verbose=2", path)
	if err != nil {
		return result.output, err
	}
	if result.code != 0 {
		return result.output, fmt.Errorf("codesign --verify %s: exit %d: %s", path, result.code, result.output)
	}
	return result.output, nil
}

// Candidate is a tool to put in the staged copy under the name the engine
// expects. SHA256, when set, is what the staged file must have.
type Candidate struct {
	File   string `json:"file"`
	As     string `json:"as"`
	Path   string `json:"path"`
	Bytes  int64  `json:"bytes"`
	SHA256 string `json:"sha256"`
}

// ReadCandidateTools reads the files of dir. table maps an upstream file name to
// the engine's name; any other entry is refused.
func ReadCandidateTools(dir string, table map[string]string, label string) ([]Candidate, error) {
	if len(table) == 0 {
		return nil, fmt.Errorf("%s is unsupported on this platform (no name table)", label)
	}
	if info, err := os.Lstat(dir); err != nil || !info.IsDir() {
		return nil, fmt.Errorf("%s is not a directory: %s", label, dir)
	}
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil, err
	}
	var unknown, known []string
	for name := range table {
		known = append(known, name)
	}
	sort.Strings(known)
	for _, entry := range entries {
		if _, ok := table[entry.Name()]; !ok {
			unknown = append(unknown, entry.Name())
		}
	}
	if len(unknown) > 0 {
		return nil, fmt.Errorf("%s has unrecognised entries: %s", label, strings.Join(unknown, ", "))
	}
	if len(entries) == 0 {
		return nil, fmt.Errorf("%s has no recognised tool (%s)", label, strings.Join(known, ", "))
	}
	var out []Candidate
	for _, entry := range entries {
		path := filepath.Join(dir, entry.Name())
		info, err := os.Lstat(path)
		if err != nil {
			return nil, err
		}
		if !info.Mode().IsRegular() || info.Size() <= 0 {
			return nil, fmt.Errorf("%s %s must be a non-empty regular file", label, entry.Name())
		}
		real, err := realPath(path)
		if err != nil {
			return nil, err
		}
		hash, err := hashRegular(real)
		if err != nil {
			return nil, err
		}
		out = append(out, Candidate{File: entry.Name(), As: table[entry.Name()], Path: real, Bytes: info.Size(), SHA256: hash})
	}
	return out, nil
}

// StageOptions describes the staged copy.
type StageOptions struct {
	// GOOS is runtime.GOOS when empty.
	GOOS                string
	Out                 string
	InstalledRuntimeDir string
	EngineSource        string
	EngineName          string
	Candidates          []Candidate
}

// StagedApp is the staged bundle, by real paths.
type StagedApp struct {
	StageApp        string            `json:"stageApp"`
	Engine          string            `json:"engine"`
	Resources       string            `json:"resources"`
	Runtime         string            `json:"runtime"`
	CandidateStaged map[string]string `json:"candidateStaged"`
}

func plainName(name string) bool {
	return name != "" && name != "." && name != ".." && filepath.Base(name) == name
}

func copyExecutable(src, dst, expected string) error {
	if _, err := e2e.CopyVerified(src, dst, expected); err != nil {
		return err
	}
	return os.Chmod(dst, 0o755)
}

// StageAppCopy builds <out>/Stage.app (macOS): a copy of the installed runtime
// folder, a byte-checked copy of the installed engine, and each candidate tool
// over its engine-expected name. A Stage.app already there is refused.
func StageAppCopy(o StageOptions) (StagedApp, error) {
	var none StagedApp
	goos := o.GOOS
	if goos == "" {
		goos = runtime.GOOS
	}
	if goos != "darwin" {
		return none, errors.New("staged bundle layout is implemented for darwin only")
	}
	if !plainName(o.EngineName) {
		return none, fmt.Errorf("engine name is not a file name: %q", o.EngineName)
	}
	stageApp := filepath.Join(o.Out, "Stage.app")
	if _, err := os.Lstat(stageApp); !errors.Is(err, fs.ErrNotExist) {
		return none, fmt.Errorf("stage must be fresh: %s", stageApp)
	}
	installed, err := realPath(o.InstalledRuntimeDir)
	if err != nil {
		return none, fmt.Errorf("installed runtime: %w", err)
	}
	if info, err := os.Stat(installed); err != nil || !info.IsDir() {
		return none, fmt.Errorf("installed runtime is not a directory: %s", installed)
	}
	macos := filepath.Join(stageApp, "Contents", "MacOS")
	resources := filepath.Join(stageApp, "Contents", "Resources")
	for _, dir := range []string{macos, resources} {
		if err := os.MkdirAll(dir, 0o755); err != nil {
			return none, err
		}
	}
	runtimeDir := filepath.Join(resources, "runtime")
	if err := e2e.CopyTree(installed, runtimeDir, e2e.NewCopyOptions(true, true)); err != nil {
		return none, err
	}
	if err := copyExecutable(o.EngineSource, filepath.Join(macos, o.EngineName), ""); err != nil {
		return none, err
	}
	staged := map[string]string{}
	for _, candidate := range o.Candidates {
		if !plainName(candidate.As) {
			return none, fmt.Errorf("candidate name is not a file name: %q", candidate.As)
		}
		target := filepath.Join(runtimeDir, candidate.As)
		// Removed first: a link here must not be written through.
		if err := os.Remove(target); err != nil && !errors.Is(err, fs.ErrNotExist) {
			return none, err
		}
		if err := copyExecutable(candidate.Path, target, candidate.SHA256); err != nil {
			return none, err
		}
		real, err := realPath(target)
		if err != nil {
			return none, err
		}
		staged[candidate.As] = real
	}
	real, err := realPath(stageApp)
	if err != nil {
		return none, err
	}
	return StagedApp{
		StageApp:        real,
		Engine:          filepath.Join(real, "Contents", "MacOS", o.EngineName),
		Resources:       filepath.Join(real, "Contents", "Resources"),
		Runtime:         filepath.Join(real, "Contents", "Resources", "runtime"),
		CandidateStaged: staged,
	}, nil
}

// BinaryEvidence is what a staged program showed.
type BinaryEvidence struct {
	Path          string `json:"path"`
	Quarantine    bool   `json:"quarantine"`
	VersionOK     bool   `json:"version_ok"`
	Version       string `json:"version"`
	VersionOutput string `json:"version_output"`
}

// StagedBinaryEvidence reads a program's quarantine mark and what it prints for
// versionArgs (--version when none).
func StagedBinaryEvidence(path string, versionArgs ...string) (BinaryEvidence, error) {
	if len(versionArgs) == 0 {
		versionArgs = []string{"--version"}
	}
	quarantine, err := HasQuarantine(path)
	if err != nil {
		return BinaryEvidence{}, err
	}
	result, err := runTool(path, versionArgs...)
	line, _, _ := strings.Cut(result.output, "\n")
	evidence := BinaryEvidence{
		Path:          path,
		Quarantine:    quarantine,
		VersionOK:     err == nil && result.code == 0,
		Version:       line,
		VersionOutput: result.output[:min(len(result.output), 300)],
	}
	return evidence, nil
}
