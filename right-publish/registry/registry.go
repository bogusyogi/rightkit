// Package registry publishes RightKit's own crates and npm packages from a commit that Gate has passed.
package registry

import (
	"archive/tar"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"
	"time"
)

// Command is one program to run.
type Command struct {
	Name  string
	Args  []string
	Dir   string
	Env   []string
	Limit time.Duration
	Out   io.Writer
}

type Publisher struct {
	Repo   string
	Commit string
	// CheckOnly does everything up to the first upload, and then stops.
	CheckOnly bool
	// WithoutAssets names the crates that may go out although some of their tests skip without assets this machine may not have.
	WithoutAssets []string

	Index string
	NPM   string
	Run   func(Command) (string, error)
	Token func(service string) (string, error)
	Sleep func(time.Duration)
	Log   func(string)
	Gate  string
	Cargo string
	// System and Home decide how npm is started and signed in to.
	System string
	Home   func() (string, error)

	tree string
}

func New(repo, commit string) (*Publisher, error) {
	repo, err := filepath.Abs(repo)
	if err != nil {
		return nil, err
	}
	return &Publisher{
		Repo: repo, Commit: commit,
		Index: "https://index.crates.io", NPM: "https://registry.npmjs.org",
		Run: run, Token: keychainToken, Sleep: time.Sleep,
		System: runtime.GOOS, Home: accountHome,
		Log: func(line string) { fmt.Fprintln(os.Stderr, line) },
	}, nil
}

func run(c Command) (string, error) {
	ctx := context.Background()
	if c.Limit > 0 {
		var cancel context.CancelFunc
		ctx, cancel = context.WithTimeout(ctx, c.Limit)
		defer cancel()
	}
	cmd := exec.CommandContext(ctx, c.Name, c.Args...)
	hideWindow(cmd)
	cmd.Dir, cmd.Env, cmd.WaitDelay = c.Dir, c.Env, 10*time.Second
	var out, problems strings.Builder
	cmd.Stdout, cmd.Stderr = &out, &problems
	if c.Out != nil {
		cmd.Stdout = c.Out
	}
	err := cmd.Run()
	if ctx.Err() != nil {
		return out.String(), fmt.Errorf("no answer within %s", c.Limit)
	}
	if err != nil {
		said := strings.TrimSpace(problems.String())
		if said == "" {
			said = strings.TrimSpace(out.String())
		}
		return out.String(), fmt.Errorf("%w: %s", err, lastLines(said, 6))
	}
	return out.String(), nil
}

func lastLines(text string, count int) string {
	lines := strings.Split(strings.ReplaceAll(text, "\r\n", "\n"), "\n")
	return strings.Join(lines[max(0, len(lines)-count):], " | ")
}

func (p *Publisher) git(args ...string) (string, error) {
	out, err := p.Run(Command{Name: "git", Args: args, Dir: p.Repo})
	if err != nil {
		return "", fmt.Errorf("git %s: %w", args[0], err)
	}
	return strings.TrimSpace(out), nil
}

var commitID = regexp.MustCompile(`^[0-9a-f]{7,40}$`)

// resolve holds the commit to what is on origin/main: nothing else is ever published.
func (p *Publisher) resolve() error {
	if !commitID.MatchString(p.Commit) {
		return fmt.Errorf("the commit must be 7 to 40 hex digits, not %q", p.Commit)
	}
	full, err := p.git("rev-parse", "--verify", p.Commit+"^{commit}")
	if err != nil {
		return err
	}
	if _, err := p.git("fetch", "-q", "origin", "main"); err != nil {
		return err
	}
	if _, err := p.git("merge-base", "--is-ancestor", full, "origin/main"); err != nil {
		return fmt.Errorf("%s is not on origin/main: push it first", full)
	}
	p.Commit = full
	p.tree, err = p.git("rev-parse", full+"^{tree}")
	return err
}

// unpack writes the commit's files, or only the named ones, to a new folder. The checkout itself is never read.
func (p *Publisher) unpack(into string, paths ...string) error {
	reader, writer := io.Pipe()
	done := make(chan error, 1)
	go func() {
		args := append([]string{"-c", "core.autocrlf=false", "archive", "--format=tar", p.Commit}, paths...)
		_, err := p.Run(Command{Name: "git", Args: args, Dir: p.Repo, Out: writer})
		writer.CloseWithError(err)
		done <- err
	}()
	err := untar(reader, into)
	reader.CloseWithError(errors.New("unpacking stopped"))
	if archived := <-done; err == nil {
		err = archived
	}
	if err != nil {
		return fmt.Errorf("unpacking %s: %w", p.Commit[:12], err)
	}
	return nil
}

func untar(from io.Reader, into string) error {
	root, err := os.OpenRoot(into)
	if err != nil {
		return err
	}
	defer root.Close()
	files := tar.NewReader(from)
	for {
		h, err := files.Next()
		if err == io.EOF {
			_, err = io.Copy(io.Discard, from)
			return err
		}
		if err != nil {
			return err
		}
		name := filepath.FromSlash(strings.TrimSuffix(h.Name, "/"))
		switch h.Typeflag {
		case tar.TypeXGlobalHeader:
		case tar.TypeDir:
			err = root.MkdirAll(name, 0o755)
		case tar.TypeSymlink:
			if err = root.MkdirAll(filepath.Dir(name), 0o755); err == nil {
				err = root.Symlink(h.Linkname, name)
			}
		case tar.TypeReg:
			err = writeFile(root, name, h.FileInfo().Mode().Perm(), files)
		default:
			err = fmt.Errorf("%s has an unknown type", h.Name)
		}
		if err != nil {
			return err
		}
	}
}

func writeFile(root *os.Root, name string, mode os.FileMode, from io.Reader) error {
	if err := root.MkdirAll(filepath.Dir(name), 0o755); err != nil {
		return err
	}
	file, err := root.OpenFile(name, os.O_CREATE|os.O_EXCL|os.O_WRONLY, mode)
	if err != nil {
		return err
	}
	_, err = io.Copy(file, from)
	return errors.Join(err, file.Close())
}

type storedPass struct {
	Commit     string                     `json:"commit"`
	Tree       string                     `json:"tree"`
	To         string                     `json:"to"`
	ClassA     string                     `json:"class_a"`
	Tests      string                     `json:"tests_status"`
	Build      string                     `json:"build_digest"`
	Test       string                     `json:"test_digest"`
	Workspaces map[string]json.RawMessage `json:"workspaces"`
}

var digest = regexp.MustCompile(`^[0-9a-f]{64}$`)

// passed asks Gate for its own record of the build and the tests of one workspace on this exact commit.
func (p *Publisher) passed(workspace string) error {
	_, err := p.stored(workspace, "build")
	return err
}

func (p *Publisher) stored(workspace, stage string) (storedPass, error) {
	var stored storedPass
	gate, err := p.gate()
	if err != nil {
		return stored, err
	}
	out, err := p.Run(Command{Name: gate, Args: []string{"stored", p.Repo, "--commit", p.Commit, "--to", stage, "--workspace", workspace}, Dir: p.Repo, Limit: 2 * time.Minute})
	if err == nil {
		err = json.Unmarshal([]byte(out), &stored)
	}
	if err == nil {
		err = stored.problem(p.Commit, p.tree, workspace)
	}
	if err != nil {
		return stored, fmt.Errorf("Gate holds no passing %s of %s at %s (run `gate build . --to %s --commit %s --workspace %s` first): %w", stage, workspace, p.Commit[:12], stage, p.Commit, workspace, err)
	}
	return stored, nil
}

func (s storedPass) problem(commit, tree, workspace string) error {
	_, listed := s.Workspaces[workspace]
	switch {
	case s.Commit != commit:
		return fmt.Errorf("it answered for commit %q", s.Commit)
	case s.Tree != tree:
		return fmt.Errorf("it answered for tree %q", s.Tree)
	case s.To != "build" && s.To != "compile" && s.To != "package":
		return fmt.Errorf("it answered for stage %q", s.To)
	case s.ClassA != "pass":
		return fmt.Errorf("its checks are %q", s.ClassA)
	case s.Tests != "pass":
		return fmt.Errorf("its tests are %q", s.Tests)
	case !digest.MatchString(s.Build) || !digest.MatchString(s.Test):
		return errors.New("it gave no digest of the build or the tests")
	case !listed:
		return errors.New("it lists no such workspace")
	}
	return nil
}

func (p *Publisher) gate() (string, error) {
	if p.Gate != "" {
		return p.Gate, nil
	}
	home, err := accountHome()
	if err != nil {
		return "", err
	}
	file := filepath.Join(home, "Library", "RustRight", "bin", "gate")
	if runtime.GOOS == "windows" {
		file = filepath.Join(home, "AppData", "Local", "RustRight", "bin", "gate.exe")
	}
	if _, err := os.Stat(file); err != nil {
		return "", fmt.Errorf("Gate is not installed: %w", err)
	}
	p.Gate = file
	return file, nil
}

// get returns the status and the body; an address that has nothing (404) is an answer, not an error.
func get(address, accept string) (int, []byte, error) {
	request, err := http.NewRequest(http.MethodGet, address, nil)
	if err != nil {
		return 0, nil, err
	}
	request.Header.Set("User-Agent", "right-publish")
	request.Header.Set("Cache-Control", "no-cache")
	if accept != "" {
		request.Header.Set("Accept", accept)
	}
	answer, err := (&http.Client{Timeout: 30 * time.Second}).Do(request)
	if err != nil {
		return 0, nil, err
	}
	defer answer.Body.Close()
	body, err := io.ReadAll(io.LimitReader(answer.Body, 64<<20))
	return answer.StatusCode, body, err
}

// scratch is a new folder on the work disk, not in the checkout.
func scratch() (string, error) {
	for _, folder := range []string{"/Volumes/D/scratch", `D:\scratch`} {
		if info, err := os.Stat(folder); err == nil && info.IsDir() && filepath.IsAbs(folder) {
			return os.MkdirTemp(folder, "right-publish-")
		}
	}
	return os.MkdirTemp("", "right-publish-")
}
