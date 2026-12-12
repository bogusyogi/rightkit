// Package testutil is shared by RightKit's own tests: a scripted stand-in for the programs RightKit starts, and a
// git repository made for one test.
package testutil

import (
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"testing"
)

type Answer struct {
	Args   []string `json:"args"`
	Stdout string   `json:"stdout"`
	Stderr string   `json:"stderr"`
	Exit   int      `json:"exit"`
	Always bool     `json:"always"`
}

var (
	once sync.Once
	tool string
	fail error
)

// Fake builds the stand-in once and gives a copy of it scripted with those answers: the program's path, and a
// function that says which calls it has had so far.
func Fake(t *testing.T, answers ...Answer) (program string, calls func() []string) {
	t.Helper()
	once.Do(func() {
		dir, err := os.MkdirTemp("", "rightkit-faketool-")
		if err != nil {
			fail = err
			return
		}
		tool = filepath.Join(dir, "faketool")
		if runtime.GOOS == "windows" {
			tool += ".exe"
		}
		_, file, _, _ := runtime.Caller(0)
		cmd := exec.Command("go", "build", "-o", tool, "./faketool")
		cmd.Dir = filepath.Dir(file)
		if out, err := cmd.CombinedOutput(); err != nil {
			fail = &exec.Error{Name: string(out), Err: err}
		}
	})
	if fail != nil {
		t.Fatalf("building the stand-in: %v", fail)
	}
	dir := t.TempDir()
	raw, _ := json.Marshal(answers)
	if err := os.WriteFile(filepath.Join(dir, "script.json"), raw, 0o644); err != nil {
		t.Fatal(err)
	}
	t.Setenv("FAKETOOL_DIR", dir)
	return tool, func() []string {
		raw, _ := os.ReadFile(filepath.Join(dir, "calls.log"))
		return strings.Split(strings.TrimSpace(string(raw)), "\n")
	}
}

// JSON is a value as the text a tool would print.
func JSON(v any) string {
	raw, _ := json.Marshal(v)
	return string(raw)
}

// Repo is a new git repository holding those files (path to content), committed once. It gives its folder and
// the commit.
func Repo(t *testing.T, files map[string]string) (root, sha string) {
	t.Helper()
	root = t.TempDir()
	if real, err := filepath.EvalSymlinks(root); err == nil {
		root = real
	}
	Write(t, root, files)
	Git(t, root, "init", "-q", "-b", "main")
	return root, Commit(t, root, "first")
}

func Write(t *testing.T, root string, files map[string]string) {
	t.Helper()
	for name, content := range files {
		full := filepath.Join(root, filepath.FromSlash(name))
		if err := os.MkdirAll(filepath.Dir(full), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(full, []byte(content), 0o644); err != nil {
			t.Fatal(err)
		}
	}
}

func Git(t *testing.T, root string, args ...string) string {
	t.Helper()
	cmd := exec.Command("git", append([]string{"-C", root, "-c", "user.name=test", "-c", "user.email=test@example.invalid",
		"-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"}, args...)...)
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("git %s: %v\n%s", strings.Join(args, " "), err, out)
	}
	return strings.TrimSpace(string(out))
}

func Commit(t *testing.T, root, message string) string {
	t.Helper()
	Git(t, root, "add", "-A")
	Git(t, root, "commit", "-q", "--allow-empty", "-m", message)
	return Git(t, root, "rev-parse", "HEAD")
}
