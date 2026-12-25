package rundb

import (
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
)

func write(t *testing.T, path, text string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(text), 0o600); err != nil {
		t.Fatal(err)
	}
}

func remote(name, address string) string {
	return "[core]\n\tbare = false\n[remote \"" + name + "\"]\n\turl = " + address + "\n\tfetch = +refs/heads/*:refs/remotes/x/*\n"
}

func TestARepositoryIsNamedByItsRemote(t *testing.T) {
	for config, want := range map[string]string{
		remote("origin", "https://github.com/Some-Org/Thing.git"):                                                      "github.com/some-org/thing",
		remote("origin", "https://me:secret@github.com/some-org/thing/"):                                               "github.com/some-org/thing",
		remote("origin", "git@github.com:Some-Org/thing.git"):                                                          "github.com/some-org/thing",
		remote("origin", "ssh://git@GitHub.com:22/some-org/thing"):                                                     "github.com/some-org/thing",
		remote("origin", "https://git.example.org/Some/Thing"):                                                         "git.example.org/Some/Thing",
		remote("upstream", "https://github.com/a/b"):                                                                   "github.com/a/b",
		remote("fork", "https://github.com/a/b") + remote("origin", "https://github.com/c/d"):                          "github.com/c/d",
		remote("one", "https://github.com/a/b") + remote("two", "https://github.com/c/d"):                              "",
		"[REMOTE \"origin\"] url = \"https://github.com/a/b\"\n":                                                       "github.com/a/b",
		remote("origin", "git@work:a/b.git"):                                                                           "",
		remote("origin", "gh.x:a/b") + "[url \"git@github.com:\"]\n\tinsteadOf = gh.x:\n":                              "",
		remote("origin", "/srv/git/thing.git"):                                                                         "",
		remote("origin", `C:\git\thing`):                                                                               "",
		remote("origin", "file:///srv/git/thing.git"):                                                                  "",
		remote("origin", "../thing"):                                                                                   "",
		"[core]\n\tbare = false\n":                                                                                     "",
		"# [remote \"origin\"]\n;url = https://github.com/a/b\n[branch \"main\"]\n\turl = https://github.com/not/it\n": "",
	} {
		dir := t.TempDir()
		write(t, filepath.Join(dir, ".git", "config"), config)
		if got := RepoOf(dir); got != want {
			t.Errorf("%q, not %q, for\n%s", got, want, config)
		}
	}
}

func TestARepositoryWithoutARemoteKeepsOneRandomID(t *testing.T) {
	dir, other := t.TempDir(), t.TempDir()
	for _, d := range []string{dir, other} {
		write(t, filepath.Join(d, ".git", "config"), "[core]\n")
	}
	if RepoOf(dir) != "" {
		t.Fatal("it has a name before one was made")
	}
	if left, _ := os.ReadDir(filepath.Join(dir, ".git")); len(left) != 1 {
		t.Fatal("asking for the name made a file")
	}
	names := make([]string, 20)
	var all sync.WaitGroup
	for i := range names {
		all.Go(func() { names[i] = NameRepo(filepath.Join(dir)) })
	}
	all.Wait()
	for _, name := range names {
		if name != names[0] || !strings.HasPrefix(name, "id:") || len(name) != 35 {
			t.Fatalf("%q", names)
		}
	}
	if RepoOf(dir) != names[0] || NameRepo(other) == names[0] {
		t.Error("the id is not kept, or two repositories have one")
	}
	if left, _ := os.ReadDir(filepath.Join(dir, ".git", "rightkit")); len(left) != 1 {
		t.Errorf("parts are left: %v", left)
	}
	write(t, filepath.Join(dir, ".git", "config"), remote("origin", "https://github.com/a/b"))
	if NameRepo(dir) != "github.com/a/b" {
		t.Error("a remote that came later does not name it")
	}
	if nowhere := t.TempDir(); commonDir(nowhere) == "" && NameRepo(nowhere) != "" {
		t.Error("a folder that is no repository has a name")
	}
}

func TestWorktreesAndSubmodulesAreNamedByTheirOwnGitFolder(t *testing.T) {
	dir := t.TempDir()
	main, tree, sub := filepath.Join(dir, "main"), filepath.Join(dir, "tree"), filepath.Join(dir, "main", "sub")
	write(t, filepath.Join(main, ".git", "config"), "[core]\n")
	write(t, filepath.Join(main, ".git", "worktrees", "tree", "commondir"), "../..\n")
	write(t, filepath.Join(tree, ".git"), "gitdir: "+filepath.ToSlash(filepath.Join(main, ".git", "worktrees", "tree"))+"\n")
	write(t, filepath.Join(main, ".git", "modules", "sub", "config"), remote("origin", "https://github.com/a/sub"))
	write(t, filepath.Join(sub, ".git"), "gitdir: ../.git/modules/sub\n")
	inside := filepath.Join(tree, "a", "b")
	if err := os.MkdirAll(inside, 0o700); err != nil {
		t.Fatal(err)
	}
	if id := NameRepo(inside); id == "" || id != RepoOf(main) {
		t.Errorf("a worktree is %q and its repository %q", id, RepoOf(main))
	}
	if got := RepoOf(sub); got != "github.com/a/sub" {
		t.Errorf("a submodule is %q", got)
	}
	write(t, filepath.Join(dir, "odd", ".git"), "nothing")
	if got := NameRepo(filepath.Join(dir, "odd")); got != "" {
		t.Errorf("a .git file that leads nowhere gives %q", got)
	}
}
