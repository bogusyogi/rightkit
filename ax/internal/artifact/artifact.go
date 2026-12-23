// Package artifact binds a gate to the thing a user actually receives: a
// directory outside the source repository, digested before and after the run.
// A gate that changed its artifact, or ran against the source tree, proved
// nothing about the shipped product.
package artifact

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
)

// Token is the only spelling a manifest may use for the artifact root.
const Token = "${ARTIFACT_ROOT}"

// Proof records the digest of the artifact before and after a gate ran.
type Proof struct {
	Isolation string  `json:"isolation"`
	Algorithm string  `json:"algorithm"`
	Before    string  `json:"before"`
	After     *string `json:"after"`
	Immutable *bool   `json:"immutable"`
}

// Artifact is a resolved external clean-room directory.
type Artifact struct {
	Root   string `json:"root"`
	Digest string `json:"digest"`
	Proof  Proof  `json:"proof"`
}

// Command is a manifest command with the artifact token replaced.
type Command struct {
	Command string   `json:"command"`
	Args    []string `json:"args"`
	Cwd     string   `json:"cwd"`
}

func inside(root, candidate string) bool {
	rel, err := filepath.Rel(root, candidate)
	if err != nil {
		return false
	}
	return rel == "." || (rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator)) && !filepath.IsAbs(rel))
}

func exists(path string) bool {
	_, err := os.Lstat(path)
	return err == nil
}

func isDir(path string) bool {
	info, err := os.Lstat(path)
	return err == nil && info.IsDir()
}

func digestTree(root string) (string, error) {
	var entries []string
	var walk func(dir string) error
	walk = func(dir string) error {
		items, err := os.ReadDir(dir)
		if err != nil {
			return err
		}
		names := make([]string, 0, len(items))
		for _, item := range items {
			names = append(names, item.Name())
		}
		sort.Strings(names)
		for _, name := range names {
			path := filepath.Join(dir, name)
			info, err := os.Lstat(path)
			if err != nil {
				return err
			}
			rel, _ := filepath.Rel(root, path)
			rel = filepath.ToSlash(rel)
			switch {
			case info.Mode()&os.ModeSymlink != 0:
				return fmt.Errorf("artifact contains symlink: %s", rel)
			case info.IsDir():
				if err := walk(path); err != nil {
					return err
				}
			case info.Mode().IsRegular():
				data, err := os.ReadFile(path)
				if err != nil {
					return err
				}
				sum := sha256.Sum256(data)
				entries = append(entries, rel+"\x00"+hex.EncodeToString(sum[:]))
			}
		}
		return nil
	}
	if err := walk(root); err != nil {
		return "", err
	}
	sum := sha256.Sum256([]byte(strings.Join(entries, "\n")))
	return hex.EncodeToString(sum[:]), nil
}

// Resolve checks that artifactRoot is a real directory outside the source
// repository and digests it.
func Resolve(repoPath, artifactRoot string) (*Artifact, error) {
	if artifactRoot == "" {
		return nil, errors.New("artifact root is required")
	}
	repo, err := filepath.EvalSymlinks(repoPath)
	if err != nil {
		return nil, fmt.Errorf("source repository cannot be resolved: %w", err)
	}
	repo, err = filepath.Abs(repo)
	if err != nil {
		return nil, err
	}
	declared := artifactRoot
	if !filepath.IsAbs(declared) {
		declared = filepath.Join(repo, declared)
	}
	declared = filepath.Clean(declared)
	// Before existence: a declaration must never name the source repository,
	// even one that is absent.
	if inside(repo, declared) {
		return nil, errors.New("artifact root must be outside source repository")
	}
	info, err := os.Lstat(declared)
	if err != nil {
		return nil, errors.New("artifact root does not exist")
	}
	if info.Mode()&os.ModeSymlink != 0 {
		return nil, errors.New("artifact root cannot be symlink")
	}
	root, err := filepath.EvalSymlinks(declared)
	if err != nil {
		return nil, errors.New("artifact root does not exist")
	}
	if inside(repo, root) || !isDir(root) {
		return nil, errors.New("artifact root must be external directory")
	}
	digest, err := digestTree(root)
	if err != nil {
		return nil, err
	}
	return &Artifact{Root: root, Digest: digest, Proof: Proof{Isolation: "external-clean-room", Algorithm: "sha256-tree-v1", Before: digest}}, nil
}

// VerifyUnchanged digests the artifact again and records whether it changed.
// A tree that can no longer be read counts as changed.
func (a *Artifact) VerifyUnchanged() {
	after, err := digestTree(a.Root)
	if err != nil {
		after = "unreadable: " + err.Error()
	}
	immutable := err == nil && after == a.Proof.Before
	a.Proof.After = &after
	a.Proof.Immutable = &immutable
}

// Unchanged reports the result of VerifyUnchanged; false before it has run.
func (a *Artifact) Unchanged() bool {
	return a != nil && a.Proof.Immutable != nil && *a.Proof.Immutable
}

func replaceToken(value, root string) (string, error) {
	if strings.Contains(value, "$ARTIFACT_ROOT") || strings.Contains(value, "${artifactRoot}") {
		return "", errors.New("legacy artifact token forbidden")
	}
	return strings.ReplaceAll(value, Token, root), nil
}

func isPathShaped(value string) bool {
	return strings.ContainsAny(value, `/\`) || filepath.IsAbs(value)
}

func (a *Artifact) confined(value, cwd, field string) (string, error) {
	lexical := value
	if !filepath.IsAbs(lexical) {
		lexical = filepath.Join(cwd, lexical)
	}
	lexical = filepath.Clean(lexical)
	if !inside(a.Root, lexical) {
		return "", fmt.Errorf("%s escapes artifact root", field)
	}
	if exists(lexical) {
		realPath, err := filepath.EvalSymlinks(lexical)
		if err != nil || !inside(a.Root, realPath) {
			return "", fmt.Errorf("%s escapes artifact root", field)
		}
	}
	return lexical, nil
}

// Bind replaces the artifact token in a manifest command and refuses a
// working directory, executable or path argument that leaves the artifact.
// label names the surface in errors ("MCP", "CLI").
func (a *Artifact) Bind(label, command string, args []string, cwd string) (*Command, error) {
	if cwd != Token {
		return nil, fmt.Errorf("%s cwd must be exact %s token", label, Token)
	}
	boundCommand, err := replaceToken(command, a.Root)
	if err != nil {
		return nil, err
	}
	bound := &Command{Command: boundCommand, Args: make([]string, len(args)), Cwd: a.Root}
	for index, raw := range args {
		if bound.Args[index], err = replaceToken(raw, a.Root); err != nil {
			return nil, err
		}
	}
	if !isDir(bound.Cwd) {
		return nil, fmt.Errorf("%s cwd escapes artifact root", label)
	}
	if isPathShaped(bound.Command) {
		executable, err := a.confined(bound.Command, bound.Cwd, label+" executable")
		if err != nil {
			return nil, err
		}
		if !exists(executable) {
			return nil, fmt.Errorf("%s executable does not exist", label)
		}
		bound.Command = executable
	}
	for index, value := range bound.Args {
		if !isPathShaped(value) {
			continue
		}
		path, err := a.confined(value, bound.Cwd, label+" argument")
		if err != nil {
			return nil, err
		}
		if strings.Contains(args[index], Token) && !exists(path) {
			return nil, fmt.Errorf("%s token argument does not exist", label)
		}
	}
	return bound, nil
}
