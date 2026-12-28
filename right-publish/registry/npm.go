package registry

import (
	"crypto/sha1"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	"github.com/pelletier/go-toml/v2"
)

const (
	npmToken    = "npm-rightkit-publish"
	installList = "application/vnd.npm.install-v1+json"
	npmTries    = 60
	npmPause    = 15 * time.Second
)

var (
	packageName = regexp.MustCompile(`^@rightkit/[a-z0-9-]+$`)
	distTag     = regexp.MustCompile(`^[a-z][a-z0-9._-]{0,31}$`)
	likeVersion = regexp.MustCompile(`^v[0-9]`)
	storeFolder = regexp.MustCompile(`^v[0-9]+$`)
)

type npmVersion struct {
	Version string
	Dist    struct{ Shasum string }
}

// Package publishes one npm package, packed from the commit's own files or, when its package.json says so, by Gate.
func (p *Publisher) Package(name, tag string) error {
	if !packageName.MatchString(name) {
		return fmt.Errorf("%q is not a RightKit package", name)
	}
	if tag != "" && (!distTag.MatchString(tag) || likeVersion.MatchString(tag)) {
		return fmt.Errorf("the tag must be a short lowercase word such as rc, not %q", tag)
	}
	if p.System != "darwin" && p.System != "windows" {
		return errors.New("npm packages are published from the Mac or the Windows machine")
	}
	if err := p.resolve(); err != nil {
		return err
	}
	folder := "packages/" + strings.TrimPrefix(name, "@rightkit/")
	text, err := p.git("show", p.Commit+":"+folder+"/package.json")
	if err != nil {
		return err
	}
	var manifest struct {
		Name, Version string
		Rightkit      struct {
			PackedBy string `json:"packedBy"`
		}
	}
	if err := json.Unmarshal([]byte(text), &manifest); err != nil {
		return fmt.Errorf("%s/package.json: %w", folder, err)
	}
	if manifest.Name != name || manifest.Version == "" {
		return fmt.Errorf("%s/package.json is %q %q, not %s", folder, manifest.Name, manifest.Version, name)
	}
	if by := manifest.Rightkit.PackedBy; by != "" && by != "gate" {
		return fmt.Errorf("%s/package.json: packedBy is %q, and only gate is known", folder, by)
	}
	version := manifest.Version
	if strings.Contains(version, "-") && (tag == "" || tag == "latest") {
		return fmt.Errorf("%s is a pre-release: give it a tag other than latest, such as --tag rc", version)
	}
	live, err := p.onNPM(name, version)
	if err != nil {
		return err
	}
	if live != nil {
		return fmt.Errorf("%s %s is already on npm: bump the version", name, version)
	}
	if err := p.notRed(name, folder); err != nil {
		return err
	}
	workspace, err := p.checks(folder)
	if err != nil {
		return err
	}
	work, err := scratch()
	if err != nil {
		return err
	}
	defer os.RemoveAll(work)
	var archive string
	if manifest.Rightkit.PackedBy == "gate" {
		archive, err = p.packedByGate(workspace, work)
	} else {
		archive, err = p.pack(name, folder, work)
	}
	if err != nil {
		return err
	}
	if err := p.noPackedSecrets(archive, folder, work); err != nil {
		return err
	}
	bytes, err := os.ReadFile(archive)
	if err != nil {
		return err
	}
	want := fmt.Sprintf("%x", sha1.Sum(bytes))
	if p.CheckOnly {
		p.Log(fmt.Sprintf("%s %s can be published, sha1 %s", name, version, want))
		return nil
	}
	failed := p.upload(archive, tag, work)
	tries := npmTries
	if failed != nil {
		tries = 2
	}
	return p.arrived(name, version, tag, want, tries, failed)
}

// checks runs Gate's own checks of the package, in the workspace that .gate.toml gives it, and names that workspace.
func (p *Publisher) checks(folder string) (string, error) {
	text, err := p.git("show", p.Commit+":.gate.toml")
	if err != nil {
		return "", err
	}
	var settings struct {
		Workspace map[string]struct {
			Dir string `toml:"dir"`
		} `toml:"workspace"`
	}
	if err := toml.Unmarshal([]byte(text), &settings); err != nil {
		return "", fmt.Errorf(".gate.toml: %w", err)
	}
	workspace := ""
	for id, w := range settings.Workspace {
		if w.Dir == folder {
			workspace = id
		}
	}
	if workspace == "" {
		return "", fmt.Errorf("%s has no workspace in .gate.toml, so Gate does not check it", folder)
	}
	gate, err := p.gate()
	if err != nil {
		return "", err
	}
	p.Log(fmt.Sprintf("checking %s with Gate", workspace))
	if _, err := p.Run(Command{Name: gate, Args: []string{"preflight", p.Repo, "--commit", p.Commit, "--workspace", workspace}, Dir: p.Repo, Limit: 15 * time.Minute}); err != nil {
		return "", fmt.Errorf("Gate's checks of %s failed, nothing was published: %w", workspace, err)
	}
	return workspace, nil
}

// packedByGate copies the archive that Gate's package step made from this commit. A package whose files a compiler makes
// has them neither in git nor in reach of pnpm, so packing the commit would publish it without them.
func (p *Publisher) packedByGate(workspace, work string) (string, error) {
	record, err := p.stored(workspace, "package")
	if err != nil {
		return "", err
	}
	var kept struct {
		Stored []struct {
			Step, Folder string
			Sha256       map[string]string
		}
	}
	if err := json.Unmarshal(record.Workspaces[workspace], &kept); err != nil {
		return "", fmt.Errorf("Gate's record of %s: %w", workspace, err)
	}
	from, want, archives := "", "", 0
	for _, step := range kept.Stored {
		for file, sum := range step.Sha256 {
			if strings.HasPrefix(step.Step, "package:") && strings.HasSuffix(file, ".tgz") {
				from, want, archives = filepath.Join(step.Folder, filepath.FromSlash(file)), sum, archives+1
			}
		}
	}
	if archives != 1 {
		return "", fmt.Errorf("Gate's package step of %s made %d archives, not one", workspace, archives)
	}
	bytes, err := os.ReadFile(from)
	if err != nil {
		return "", err
	}
	if got := fmt.Sprintf("%x", sha256.Sum256(bytes)); got != want {
		return "", fmt.Errorf("%s has sha256 %s, and Gate stored %s", from, got, want)
	}
	archive := filepath.Join(work, filepath.Base(from))
	return archive, os.WriteFile(archive, bytes, 0o600)
}

func (p *Publisher) pack(name, folder, work string) (string, error) {
	store, err := storeOf(p.Repo)
	if err != nil {
		return "", err
	}
	tree := filepath.Join(work, "tree")
	if err := os.Mkdir(tree, 0o755); err != nil {
		return "", err
	}
	if err := p.unpack(tree); err != nil {
		return "", err
	}
	for _, step := range []struct {
		what, dir string
		args      []string
	}{
		{"installing its dependencies", tree, []string{"install", "--frozen-lockfile", "--offline", "--ignore-scripts", "--ignore-pnpmfile", "--store-dir", store, "--filter", name + "..."}},
		{"building the packages it needs", tree, []string{"-r", "--filter", name + "^...", "run", "--if-present", "build"}},
		{"packing it", filepath.Join(tree, filepath.FromSlash(folder)), []string{"pack", "--pack-destination", work}},
	} {
		if _, err := p.Run(p.script("pnpm", step.args, step.dir, nil)); err != nil {
			return "", fmt.Errorf("%s: %s: %w", name, step.what, err)
		}
	}
	found, err := filepath.Glob(filepath.Join(work, "*.tgz"))
	if err != nil || len(found) != 1 {
		return "", fmt.Errorf("packing %s made %d archives, not one", name, len(found))
	}
	return found[0], nil
}

// script starts pnpm or npm, which on Windows are command files that only cmd.exe can start.
func (p *Publisher) script(name string, args []string, dir string, env []string) Command {
	c := Command{Name: name, Args: args, Dir: dir, Env: env, Limit: 20 * time.Minute}
	if p.System == "windows" {
		c.Name, c.Args = "cmd.exe", append([]string{"/d", "/s", "/c", name}, args...)
	}
	return c
}

var storeLine = regexp.MustCompile(`"?storeDir"?\s*:\s*"?([^"\r\n]+)"?`)

// storeOf is the pnpm store the checkout was installed from, so that packing needs no network.
func storeOf(repo string) (string, error) {
	file := filepath.Join(repo, "node_modules", ".modules.yaml")
	text, err := os.ReadFile(file)
	if err != nil {
		return "", fmt.Errorf("install the checkout once, so its pnpm store is known: %w", err)
	}
	found := storeLine.FindSubmatch(text)
	if found == nil {
		return "", fmt.Errorf("%s names no store", file)
	}
	store := strings.TrimSpace(string(found[1]))
	if storeFolder.MatchString(filepath.Base(store)) {
		store = filepath.Dir(store)
	}
	return store, nil
}

func (p *Publisher) upload(archive, tag, work string) error {
	args := []string{"publish", archive, "--access", "public", "--provenance=false", "--registry", p.NPM + "/"}
	if tag != "" {
		args = append(args, "--tag", tag)
	}
	if p.System == "windows" {
		home, err := p.Home()
		if err != nil {
			return err
		}
		signIn := filepath.Join(home, ".npmrc")
		if _, err := os.Stat(signIn); err != nil {
			return fmt.Errorf("this account has no npm sign-in: %w", err)
		}
		_, err = p.Run(p.script("npm", append(args, "--userconfig", signIn), work, nil))
		return err
	}
	token, err := p.Token(npmToken)
	if err != nil {
		return err
	}
	// npm reads the value from the environment, so the file holds only its name.
	settings := filepath.Join(work, "npmrc")
	if err := os.WriteFile(settings, []byte("//registry.npmjs.org/:_authToken=${RIGHTKIT_NPM_TOKEN}\n"), 0o600); err != nil {
		return err
	}
	if _, err = p.Run(p.script("npm", append(args, "--userconfig", settings), work, append(os.Environ(), "RIGHTKIT_NPM_TOKEN="+token))); err != nil {
		return errors.New(strings.ReplaceAll(err.Error(), token, "<redacted>"))
	}
	return nil
}

// arrived waits until npm serves the packed bytes and an install can find them, which npm updates later than the version's own page.
func (p *Publisher) arrived(name, version, tag, want string, tries int, failed error) error {
	last := "npm does not list it"
	for try := 1; ; try++ {
		live, err := p.onNPM(name, version)
		switch {
		case err != nil:
			last = err.Error()
		case live != nil && live.Dist.Shasum != want:
			return fmt.Errorf("npm holds %s %s with sha1 %s, not the packed %s", name, version, live.Dist.Shasum, want)
		case live != nil && p.installable(name, version, tag):
			p.Log(fmt.Sprintf("%s %s published, sha1 %s", name, version, want))
			return nil
		case live != nil:
			last, failed, tries = "installs cannot find it yet", nil, npmTries
		}
		if try >= tries {
			break
		}
		p.Sleep(npmPause)
	}
	if failed != nil {
		return fmt.Errorf("publishing %s %s: %w", name, version, failed)
	}
	return fmt.Errorf("%s %s was uploaded, but %s: look at npm before publishing it again", name, version, last)
}

func (p *Publisher) onNPM(name, version string) (*npmVersion, error) {
	address := p.NPM + "/" + url.PathEscape(name)
	status, body, err := get(address+"/"+version, "application/json")
	if err != nil {
		return nil, err
	}
	if status == http.StatusOK {
		var live npmVersion
		if err := json.Unmarshal(body, &live); err != nil || live.Version != version || live.Dist.Shasum == "" {
			return nil, fmt.Errorf("npm's answer about %s %s cannot be read", name, version)
		}
		return &live, nil
	}
	if list, err := p.list(name); err == nil {
		if live, ok := list.Versions[version]; ok {
			return &live, nil
		}
	}
	if status != http.StatusNotFound {
		return nil, fmt.Errorf("npm answered %d about %s %s", status, name, version)
	}
	return nil, nil
}

type npmList struct {
	Versions map[string]npmVersion
	Tags     map[string]string `json:"dist-tags"`
}

func (p *Publisher) list(name string) (npmList, error) {
	var list npmList
	status, body, err := get(p.NPM+"/"+url.PathEscape(name), installList)
	if err == nil && status != http.StatusOK {
		err = fmt.Errorf("npm answered %d about %s", status, name)
	}
	if err == nil {
		err = json.Unmarshal(body, &list)
	}
	return list, err
}

func (p *Publisher) installable(name, version, tag string) bool {
	list, err := p.list(name)
	if err != nil {
		return false
	}
	_, ok := list.Versions[version]
	return ok && (tag == "" || list.Tags[tag] == version)
}
