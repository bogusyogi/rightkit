package rundb

import (
	"errors"
	"io/fs"
	"net/url"
	"os"
	"path/filepath"
	"strings"
)

// RepoOf names the repository that a folder is in, the same on every machine:
// by its remote, else by the random id that NameRepo kept in its Git folder. It
// starts no program and writes nothing. "" is no repository, or one that has
// neither.
func RepoOf(dir string) string {
	common := commonDir(dir)
	if common == "" {
		return ""
	}
	if name := remoteName(filepath.Join(common, "config")); name != "" {
		return name
	}
	return keptID(common)
}

// NameRepo is RepoOf, and gives a repository without a remote its random id.
func NameRepo(dir string) string {
	name, common := RepoOf(dir), commonDir(dir)
	if name != "" || common == "" {
		return name
	}
	path := idFile(common)
	if os.MkdirAll(filepath.Dir(path), 0o700) != nil {
		return ""
	}
	// A link puts the id in place whole, so that two first runs agree on one. On
	// a disk without links the first to make the file wins.
	part := path + "." + NewID()
	id := []byte(newRepoID() + "\n")
	if os.WriteFile(part, id, 0o600) == nil {
		err := os.Link(part, path)
		_ = os.Remove(part)
		if err != nil && !errors.Is(err, fs.ErrExist) {
			if f, err := os.OpenFile(path, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o600); err == nil {
				_, _ = f.Write(id)
				_ = f.Close()
			}
		}
	}
	return keptID(common)
}

const idMark = "id:"

// newRepoID is Digest of an id, so that it does not begin with its time.
func newRepoID() string { return idMark + Digest(NewID())[:32] }

func idFile(common string) string { return filepath.Join(common, "rightkit", "repo-id") }

func keptID(common string) string {
	raw, err := os.ReadFile(idFile(common))
	id := strings.TrimSpace(string(raw))
	if err != nil || len(id) != len(idMark)+32 || !strings.HasPrefix(id, idMark) {
		return ""
	}
	return id
}

// commonDir is the Git folder that all worktrees of a repository share.
func commonDir(dir string) string {
	at, err := filepath.Abs(dir)
	if err != nil || dir == "" {
		return ""
	}
	for {
		git := filepath.Join(at, ".git")
		if info, err := os.Stat(git); err == nil {
			if info.IsDir() {
				return git
			}
			return linkedDir(at, git)
		}
		up := filepath.Dir(at)
		if up == at {
			return ""
		}
		at = up
	}
}

// linkedDir follows the .git file of a worktree or a submodule.
func linkedDir(at, file string) string {
	raw, err := os.ReadFile(file)
	to, found := strings.CutPrefix(strings.TrimSpace(string(raw)), "gitdir:")
	if err != nil || !found {
		return ""
	}
	git := under(at, to)
	if raw, err := os.ReadFile(filepath.Join(git, "commondir")); err == nil {
		git = under(git, string(raw))
	}
	return git
}

func under(dir, path string) string {
	path = filepath.FromSlash(strings.TrimSpace(path))
	if filepath.IsAbs(path) {
		return filepath.Clean(path)
	}
	return filepath.Join(dir, path)
}

// remoteName reads the remote called origin, or the only one there is.
func remoteName(config string) string {
	raw, err := os.ReadFile(config)
	if err != nil {
		return ""
	}
	remotes, short := map[string]string{}, []string{}
	section, name := "", ""
	for line := range strings.Lines(string(raw)) {
		line = strings.TrimSpace(line)
		if strings.HasPrefix(line, "[") {
			head, rest, _ := strings.Cut(line[1:], "]")
			section, name, _ = strings.Cut(head, " ")
			section, name = strings.ToLower(section), strings.Trim(strings.TrimSpace(name), `"`)
			line = strings.TrimSpace(rest)
		}
		key, value, found := strings.Cut(line, "=")
		if !found || strings.HasPrefix(line, "#") || strings.HasPrefix(line, ";") {
			continue
		}
		value = strings.Trim(strings.TrimSpace(value), `"`)
		switch key = strings.ToLower(strings.TrimSpace(key)); {
		case section == "remote" && key == "url" && remotes[name] == "":
			remotes[name] = value
		case section == "url" && key == "insteadof":
			short = append(short, value)
		}
	}
	at, found := remotes["origin"]
	if !found && len(remotes) == 1 {
		for _, at = range remotes {
		}
	}
	for _, s := range short {
		if s != "" && strings.HasPrefix(at, s) {
			return "" // a short form that only this repository knows
		}
	}
	return nameOf(at)
}

// nameOf is the host and path of a remote's address, without who asks and how:
// https, ssh and git@host:path give one name. A path on this machine and an SSH
// alias, a host without a dot, say nothing elsewhere and give "".
func nameOf(address string) string {
	var host, path string
	if strings.Contains(address, "://") {
		u, err := url.Parse(address)
		if err != nil || u.Scheme == "file" {
			return ""
		}
		host, path = u.Hostname(), u.Path
	} else {
		var found bool
		if host, path, found = strings.Cut(address, ":"); !found || strings.ContainsAny(host, `/\`) {
			return ""
		}
		host = host[strings.LastIndex(host, "@")+1:]
	}
	host = strings.ToLower(host)
	path = strings.TrimSuffix(strings.Trim(path, "/"), ".git")
	if !strings.Contains(host, ".") || path == "" {
		return ""
	}
	if host == "github.com" { // it takes a path in any case
		path = strings.ToLower(path)
	}
	return host + "/" + path
}
