// Package listings writes the files by which Homebrew and winget install a public release from GitHub. It uploads nothing.
package listings

import (
	"bytes"
	"cmp"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"maps"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"text/template"

	_ "embed"
)

// Config is a product's right-listings.json. In a file's name, {version} stands for the version.
type Config struct {
	Name        string   `json:"name"`
	Publisher   string   `json:"publisher"`
	Description string   `json:"description"`
	Homepage    string   `json:"homepage"`
	License     string   `json:"license"` // as an SPDX name
	Repository  string   `json:"repository"`
	Cask        *Cask    `json:"cask"`
	Formula     *Formula `json:"formula"`
	Winget      *Winget  `json:"winget"`
}

// Cask is a Mac app that updates itself.
type Cask struct {
	Token     string   `json:"token"`
	File      string   `json:"file"`
	App       string   `json:"app"`
	Processor string   `json:"processor"` // arm64, x86_64 or universal
	Macos     string   `json:"macos"`     // the oldest macOS, as Homebrew names it; empty when Homebrew itself needs a newer one
	Programs  []string `json:"programs"`  // in the app's Contents/MacOS, to be put on the PATH
}

// Formula is a command-line tool for Mac and Linux.
type Formula struct {
	Name    string            `json:"name"`
	Program string            `json:"program"` // its path in the archive, below the folder that holds everything if there is one
	Files   map[string]string `json:"files"`   // the archive for each target
}

// Winget is the Windows installer that Tauri makes.
type Winget struct {
	ID        string `json:"id"`
	File      string `json:"file"`
	Processor string `json:"processor"` // x64 or arm64
}

var (
	plain      = regexp.MustCompile(`^[^"\\#\x00-\x1f\x7f]{2,80}$`) // nothing that Ruby or YAML reads as more than text
	repository = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9][A-Za-z0-9._-]*$`)
	webPage    = regexp.MustCompile(`^https://[A-Za-z0-9._~/-]+$`)
	token      = regexp.MustCompile(`^[a-z][a-z0-9]*(-[a-z0-9]+)*$`)
	file       = regexp.MustCompile(`^[A-Za-z0-9](?:[A-Za-z0-9._-]|\{version\})*$`)
	path       = regexp.MustCompile(`^[A-Za-z0-9_-][A-Za-z0-9._-]*(/[A-Za-z0-9_-][A-Za-z0-9._-]*)*$`)
	appName    = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9 ._-]*\.app$`)
	macosName  = regexp.MustCompile(`^([a-z]+(_[a-z]+)*)?$`)
	wingetID   = regexp.MustCompile(`^[A-Za-z0-9-]{1,32}(\.[A-Za-z0-9-]{1,32}){1,7}$`)
	release    = regexp.MustCompile(`^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$`)
	sha256     = regexp.MustCompile(`^sha256:[0-9a-f]{64}$`)
	targets    = []string{"linux-arm64", "linux-x86_64", "macos-arm64", "macos-x86_64"}
)

// ReadConfig refuses a setting it does not know, so a misspelt one is never silently left out.
func ReadConfig(name string) (*Config, error) {
	text, err := os.ReadFile(name)
	if err != nil {
		return nil, err
	}
	decoder := json.NewDecoder(bytes.NewReader(text))
	decoder.DisallowUnknownFields()
	var c Config
	if err := decoder.Decode(&c); err != nil {
		return nil, fmt.Errorf("%s: %w", name, err)
	}
	if err := decoder.Decode(new(any)); !errors.Is(err, io.EOF) {
		return nil, fmt.Errorf("%s: has text after the settings", name)
	}
	if err := c.check(); err != nil {
		return nil, fmt.Errorf("%s: %w", name, err)
	}
	return &c, nil
}

func (c *Config) check() error {
	type setting struct {
		name, value string
		like        *regexp.Regexp
	}
	all := []setting{{"name", c.Name, plain}, {"publisher", c.Publisher, plain}, {"description", c.Description, plain},
		{"license", c.License, plain}, {"homepage", c.Homepage, webPage}, {"repository", c.Repository, repository}}
	if c.Cask == nil && c.Formula == nil && c.Winget == nil {
		return errors.New("has no cask, formula or winget settings")
	}
	if one := c.Cask; one != nil {
		all = append(all, setting{"cask.token", one.Token, token}, setting{"cask.file", one.File, file},
			setting{"cask.app", one.App, appName}, setting{"cask.macos", one.Macos, macosName})
		for _, program := range one.Programs {
			all = append(all, setting{"cask.programs", program, path})
		}
		if !slices.Contains([]string{"arm64", "x86_64", "universal"}, one.Processor) {
			return fmt.Errorf("cask.processor cannot be %q", one.Processor)
		}
	}
	if one := c.Formula; one != nil {
		all = append(all, setting{"formula.name", one.Name, token}, setting{"formula.program", one.Program, path})
		if len(one.Files) == 0 {
			return errors.New("formula.files is empty")
		}
		for target, name := range one.Files {
			if !slices.Contains(targets, target) {
				return fmt.Errorf("formula.files cannot have the target %q", target)
			}
			all = append(all, setting{"formula.files", name, file})
		}
	}
	if one := c.Winget; one != nil {
		all = append(all, setting{"winget.id", one.ID, wingetID}, setting{"winget.file", one.File, file})
		if one.Processor != "x64" && one.Processor != "arm64" {
			return fmt.Errorf("winget.processor cannot be %q", one.Processor)
		}
	}
	for _, one := range all {
		if !one.like.MatchString(one.value) {
			return fmt.Errorf("%s cannot be %q", one.name, one.value)
		}
	}
	return nil
}

// Download is one file of the release, as GitHub holds it.
type Download struct{ URL, SHA256 string }

//go:embed cask.rb.tmpl
var caskText string

//go:embed formula.rb.tmpl
var formulaText string

//go:embed winget.yaml.tmpl
var wingetText string

// Write reads the public release v<version> and makes the folder out, with homebrew and winget in it as their repositories hold them.
// gh runs GitHub's own tool.
func Write(c *Config, version, out string, gh func(args ...string) ([]byte, error)) (err error) {
	if !release.MatchString(version) {
		return fmt.Errorf("%q is not a version such as 1.2.3", version)
	}
	if _, err := os.Lstat(out); !errors.Is(err, fs.ErrNotExist) {
		return cmp.Or(err, fmt.Errorf("%s exists already", out))
	}
	find, err := downloads(c.Repository, version, gh)
	if err != nil {
		return err
	}
	files := map[string][]byte{}
	write := func(name, text, part string, data map[string]any) error {
		data["Config"], data["Version"] = c, version
		var made bytes.Buffer
		err := template.Must(template.New("").Parse(text)).ExecuteTemplate(&made, part, data)
		files[name] = made.Bytes()
		return err
	}
	if one := c.Cask; one != nil {
		got, err := find(one.File)
		if err != nil {
			return err
		}
		if err := write("homebrew/Casks/"+one.Token+".rb", caskText, "", map[string]any{"File": Download{strings.ReplaceAll(got.URL, version, "#{version}"), got.SHA256}}); err != nil {
			return err
		}
	}
	if one := c.Formula; one != nil {
		class := ""
		for _, part := range strings.Split(one.Name, "-") {
			class += strings.ToUpper(part[:1]) + part[1:]
		}
		type archive struct {
			Processor string
			File      Download
		}
		type system struct {
			Name  string
			Files []archive
		}
		systems := []system{{Name: "macos"}, {Name: "linux"}}
		for _, target := range slices.Sorted(maps.Keys(one.Files)) {
			got, err := find(one.Files[target])
			if err != nil {
				return err
			}
			name, processor, _ := strings.Cut(target, "-")
			i := slices.IndexFunc(systems, func(s system) bool { return s.Name == name })
			systems[i].Files = append(systems[i].Files, archive{map[string]string{"arm64": "arm", "x86_64": "intel"}[processor], got})
		}
		systems = slices.DeleteFunc(systems, func(s system) bool { return len(s.Files) == 0 })
		data := map[string]any{"Class": class, "Program": one.Program[strings.LastIndex(one.Program, "/")+1:], "Systems": systems}
		if err := write("homebrew/Formula/"+one.Name+".rb", formulaText, "", data); err != nil {
			return err
		}
	}
	if one := c.Winget; one != nil {
		got, err := find(one.File)
		if err != nil {
			return err
		}
		folder := "winget/manifests/" + strings.ToLower(one.ID[:1]) + "/" + strings.ReplaceAll(one.ID, ".", "/") + "/" + version + "/" + one.ID
		for part, suffix := range map[string]string{"version": "", "installer": ".installer", "defaultLocale": ".locale.en-US"} {
			if err := write(folder+suffix+".yaml", wingetText, part, map[string]any{"File": got, "Kind": part}); err != nil {
				return err
			}
		}
	}
	work, err := os.MkdirTemp(filepath.Dir(out), ".right-listings-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(work)
	for name, text := range files {
		name = filepath.Join(work, filepath.FromSlash(name))
		if err := errors.Join(os.MkdirAll(filepath.Dir(name), 0o755), os.WriteFile(name, text, 0o644)); err != nil {
			return err
		}
	}
	if err := os.Chmod(work, 0o755); err != nil {
		return err
	}
	return os.Rename(work, out)
}

// downloads finds files of the public release by name. The hash is GitHub's own of what it holds.
func downloads(repository, version string, gh func(args ...string) ([]byte, error)) (func(string) (Download, error), error) {
	text, err := gh("api", "repos/"+repository+"/releases/tags/v"+version)
	if err != nil {
		return nil, err
	}
	var held struct {
		Tag        string `json:"tag_name"`
		Draft      bool   `json:"draft"`
		Prerelease bool   `json:"prerelease"`
		Assets     []struct {
			Name   string `json:"name"`
			Digest string `json:"digest"`
		} `json:"assets"`
	}
	if err := json.Unmarshal(text, &held); err != nil {
		return nil, fmt.Errorf("GitHub's answer about the release: %w", err)
	}
	if held.Tag != "v"+version || held.Draft || held.Prerelease {
		return nil, fmt.Errorf("%s v%s is not a public release", repository, version)
	}
	return func(name string) (Download, error) {
		name = strings.ReplaceAll(name, "{version}", version)
		for _, asset := range held.Assets {
			if asset.Name == name && sha256.MatchString(asset.Digest) {
				return Download{"https://github.com/" + repository + "/releases/download/v" + version + "/" + name, asset.Digest[len("sha256:"):]}, nil
			}
		}
		return Download{}, fmt.Errorf("%s v%s has no file %s with a hash", repository, version, name)
	}, nil
}
