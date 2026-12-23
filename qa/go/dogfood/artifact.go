package dogfood

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"time"
)

type BinaryIdentity struct {
	Path   string
	SHA256 string
	Size   int64
}

func FileSHA256(path string) (string, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return "", err
	}
	sum := sha256.Sum256(data)
	return hex.EncodeToString(sum[:]), nil
}

func BinaryIdentityOf(path string) (BinaryIdentity, error) {
	digest, err := FileSHA256(path)
	if err != nil {
		return BinaryIdentity{}, err
	}
	info, err := os.Stat(path)
	if err != nil {
		return BinaryIdentity{}, err
	}
	return BinaryIdentity{Path: path, SHA256: "sha256:" + digest, Size: info.Size()}, nil
}

func CheckFresh(artifact map[string]any, head string, dirty bool) string {
	revision := strings.TrimSpace(stringOf(artifact["sourceRevision"]))
	if revision == "" {
		return "artifact manifest sourceRevision is empty"
	}
	if revision != strings.TrimSpace(head) {
		return fmt.Sprintf("artifact sourceRevision %s differs from HEAD %s", revision, head)
	}
	if dirty {
		return "working tree is dirty"
	}
	return ""
}

func stringOf(value any) string {
	switch typed := value.(type) {
	case nil:
		return ""
	case string:
		return typed
	default:
		return fmt.Sprint(typed)
	}
}

func GitRun(repo string, args ...string) (string, error) {
	command := "git " + strings.Join(args, " ")
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, "git", args...)
	cmd.Dir = repo
	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	err := cmd.Run()
	if ctx.Err() != nil {
		return "", fmt.Errorf("git timed out determining source state (%s)", command)
	}
	var exit *exec.ExitError
	switch {
	case errors.As(err, &exit):
		return "", fmt.Errorf("git failed with exit %d (%s): %s", exit.ExitCode(), command, strings.TrimSpace(stderr.String()))
	case err != nil:
		return "", fmt.Errorf("git could not run to determine source state (%s): %v", command, err)
	}
	return stdout.String(), nil
}

func GitState(repo string) (string, bool, error) {
	head, err := GitRun(repo, "rev-parse", "HEAD")
	if err != nil {
		return "", false, err
	}
	status, err := GitRun(repo, "status", "--porcelain")
	if err != nil {
		return "", false, err
	}
	return strings.TrimSpace(head), strings.TrimSpace(status) != "", nil
}

func installedRoot() string {
	if base := os.Getenv("LOCALAPPDATA"); base != "" {
		return filepath.Join(base, product.Name)
	}
	home, _ := os.UserHomeDir()
	return filepath.Join(home, product.Name)
}

type ResolveOptions struct {
	InstalledRoot string
	RepoDir       string
	Env           func(string) string
}

func (o ResolveOptions) getenv(name string) string {
	if o.Env != nil {
		return o.Env(name)
	}
	return os.Getenv(name)
}

func (o ResolveOptions) roots() []string {
	root := o.InstalledRoot
	if root == "" {
		root = installedRoot()
	}
	programFiles := o.getenv("PROGRAMFILES")
	if programFiles == "" {
		programFiles = `C:\Program Files`
	}
	roots := []string{resolvePath(root), resolvePath(filepath.Join(programFiles, product.Name))}
	if runtime.GOOS == "darwin" {
		roots = append(roots, resolvePath(product.MacInstalledEngine))
	}
	return roots
}

func resolvePath(path string) string {
	abs, err := filepath.Abs(path)
	if err != nil {
		abs = path
	}
	if real, err := filepath.EvalSymlinks(abs); err == nil {
		return real
	}
	return filepath.Clean(abs)
}

func within(child, parent string) bool {
	return child == parent || strings.HasPrefix(child, parent+string(filepath.Separator))
}

func ReadManifest(path string) (map[string]any, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	var manifest map[string]any
	if err := json.Unmarshal(data, &manifest); err != nil {
		return nil, err
	}
	return manifest, nil
}

func ArtifactOf(manifest map[string]any) map[string]any {
	if engine, ok := manifest["engine"].(map[string]any); ok {
		return engine
	}
	return manifest
}

var ErrNoInstalledCandidate = errors.New("the product executable variable must pin an installed engine artifact")

type noInstalledCandidate struct{}

func (noInstalledCandidate) Error() string {
	return product.ExecutableVariable + " must pin an installed engine artifact"
}

func (noInstalledCandidate) Is(target error) bool { return target == ErrNoInstalledCandidate }

func ResolveExeWithNote(opts ResolveOptions) (string, string, error) {
	override := opts.getenv(product.ExecutableVariable)
	if override == "" {
		return "", "", noInstalledCandidate{}
	}
	exe := resolvePath(override)
	info, err := os.Stat(exe)
	if !filepath.IsAbs(exe) || err != nil || info.IsDir() {
		return "", "", fmt.Errorf("%s is not an installed file: %s", product.ExecutableVariable, exe)
	}
	installed := false
	for _, root := range opts.roots() {
		if within(exe, root) {
			installed = true
		}
	}
	if !installed {
		return "", "", fmt.Errorf("%s is outside installer-owned roots: %s", product.ExecutableVariable, exe)
	}
	manifestPath := opts.getenv("DOGFOOD_ARTIFACT_MANIFEST")
	if manifestPath == "" {
		return "", "", errors.New("DOGFOOD_ARTIFACT_MANIFEST must identify the installed candidate")
	}
	manifest, err := ReadManifest(manifestPath)
	if err != nil {
		return "", "", err
	}
	artifact := ArtifactOf(manifest)
	declared := stringOf(artifact["path"])
	if declared == "" {
		declared = stringOf(artifact["binary"])
	}
	digest, err := FileSHA256(exe)
	if err != nil {
		return "", "", err
	}
	declaredDigest := strings.ToLower(strings.TrimPrefix(stringOf(artifact["sha256"]), "sha256:"))
	if resolvePath(declared) != exe || declaredDigest != digest {
		return "", "", errors.New("installed candidate path/digest does not match artifact manifest")
	}
	if stringOf(artifact["sourceRevision"]) == "" || stringOf(artifact["version"]) == "" {
		return "", "", errors.New("artifact manifest must bind sourceRevision + version")
	}
	head, dirty, err := GitState(opts.RepoDir)
	if err != nil {
		return "", "", err
	}
	note := ""
	if refusal := CheckFresh(artifact, head, dirty); refusal != "" {
		allow := opts.getenv("DOGFOOD_ALLOW_STALE")
		if allow == "" {
			return "", "", fmt.Errorf("stale artifact refused: %s", refusal)
		}
		note = fmt.Sprintf("%s; allowed: %s", refusal, allow)
	}
	return exe, note, nil
}

func ResolveExe(opts ResolveOptions) (string, error) {
	exe, _, err := ResolveExeWithNote(opts)
	return exe, err
}
