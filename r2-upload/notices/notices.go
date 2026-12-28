// Package notices writes an app's page of Rust licences, which the app ships with its other legal texts.
//
// cargo-about reads the licences of the locked crates, offline. This package keeps no licence text of its own: it runs
// cargo-about once for each Cargo.toml, puts the pages together and adds a line that names the locked crates they are for.
package notices

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"html"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

// Settings is an app's right-notices.json. Its paths are relative to that file and stay inside the repository.
type Settings struct {
	Product     string     `json:"product"`
	Output      string     `json:"output"`
	Template    string     `json:"template"`
	Config      string     `json:"config"` // cargo-about's own settings; a manifest may name others
	Manifests   []Manifest `json:"manifests"`
	Features    []string   `json:"features"`
	AllFeatures bool       `json:"allFeatures"`
	folder      string
	repository  string
}

// Manifest is one Cargo.toml that goes into the app. With more than one, each needs a label, the heading of its part.
type Manifest struct {
	Label  string `json:"label"`
	Path   string `json:"path"`
	Config string `json:"config"`
}

var feature = regexp.MustCompile(`^[A-Za-z0-9_/-]+$`)

// Read refuses a setting it does not know and a file that is not there.
func Read(path string) (*Settings, error) {
	file, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	decoder := json.NewDecoder(file)
	decoder.DisallowUnknownFields()
	var s Settings
	if err := decoder.Decode(&s); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	if err := decoder.Decode(new(any)); !errors.Is(err, io.EOF) {
		return nil, fmt.Errorf("%s: has text after the settings", path)
	}
	if s.folder, err = filepath.Abs(filepath.Dir(path)); err != nil {
		return nil, err
	}
	if s.folder, err = filepath.EvalSymlinks(s.folder); err != nil {
		return nil, err
	}
	s.repository = repositoryOf(s.folder)
	if err := s.valid(); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	return &s, nil
}

func (s *Settings) valid() error {
	if strings.TrimSpace(s.Product) == "" {
		return errors.New("product is missing")
	}
	if len(s.Manifests) == 0 {
		return errors.New("manifests is empty; name each Cargo.toml that goes into the app")
	}
	if _, err := s.inside("output", s.Output); err != nil {
		return err
	}
	if err := s.there("template", s.Template); err != nil {
		return err
	}
	if s.Config != "" {
		if err := s.there("config", s.Config); err != nil {
			return err
		}
	}
	labels := map[string]bool{}
	for i, m := range s.Manifests {
		where := fmt.Sprintf("manifests[%d]", i)
		if err := s.there(where+".path", m.Path); err != nil {
			return err
		}
		if m.Config != "" {
			if err := s.there(where+".config", m.Config); err != nil {
				return err
			}
		}
		if len(s.Manifests) > 1 && strings.TrimSpace(m.Label) == "" {
			return fmt.Errorf("%s.label is missing; it is the heading of that part", where)
		}
		if labels[m.Label] {
			return fmt.Errorf("%s.label %q is used twice", where, m.Label)
		}
		labels[m.Label] = true
	}
	if s.AllFeatures && len(s.Features) > 0 {
		return errors.New("give allFeatures or features, not both")
	}
	for _, name := range s.Features {
		if !feature.MatchString(name) {
			return fmt.Errorf("features: %q is no feature name", name)
		}
	}
	return nil
}

// inside gives the full path of a setting, and refuses one that leaves the repository, also through a link.
func (s *Settings) inside(name, value string) (string, error) {
	if strings.TrimSpace(value) == "" {
		return "", fmt.Errorf("%s is missing", name)
	}
	if filepath.IsAbs(value) || filepath.VolumeName(value) != "" {
		return "", fmt.Errorf("%s must be relative to the settings file: %s", name, value)
	}
	full := filepath.Join(s.folder, filepath.FromSlash(value))
	real := full
	if found, err := filepath.EvalSymlinks(full); err == nil {
		real = found
	} else if parent, err := filepath.EvalSymlinks(filepath.Dir(full)); err == nil {
		real = filepath.Join(parent, filepath.Base(full))
	}
	for _, path := range []string{full, real} {
		if relative, err := filepath.Rel(s.repository, path); err != nil || relative == ".." || strings.HasPrefix(relative, ".."+string(filepath.Separator)) {
			return "", fmt.Errorf("%s must stay inside the repository %s: %s", name, s.repository, value)
		}
	}
	return full, nil
}

func (s *Settings) there(name, value string) error {
	full, err := s.inside(name, value)
	if err != nil {
		return err
	}
	if info, err := os.Stat(full); err != nil || !info.Mode().IsRegular() {
		return fmt.Errorf("%s is not a file: %s", name, value)
	}
	return nil
}

func (s *Settings) path(value string) string {
	return filepath.Join(s.folder, filepath.FromSlash(value))
}

func repositoryOf(folder string) string {
	for current := folder; ; current = filepath.Dir(current) {
		if _, err := os.Stat(filepath.Join(current, ".git")); err == nil {
			return current
		}
		if filepath.Dir(current) == current {
			return folder
		}
	}
}

// Command is `right-package notices [--check] SETTINGS`.
func Command(args []string) error {
	flags := flag.NewFlagSet("notices", flag.ExitOnError)
	check := flags.Bool("check", false, "write nothing; fail when the page in the app is out of date")
	if err := flags.Parse(args); err != nil {
		return err
	}
	if flags.NArg() != 1 {
		return errors.New("notices needs the settings file")
	}
	s, err := Read(flags.Arg(0))
	if err != nil {
		return err
	}
	said := "up to date"
	if *check {
		err = s.Check()
	} else {
		said, err = s.Write()
	}
	if err == nil {
		fmt.Println(said)
	}
	return err
}

// Write makes the page and puts it in the app. It returns the file's path.
func (s *Settings) Write() (string, error) {
	page, err := s.make(cargoAbout)
	if err != nil {
		return "", err
	}
	target := s.path(s.Output)
	if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
		return "", err
	}
	return target, os.WriteFile(target, []byte(page), 0o644)
}

// Check fails when the page in the app is not the one Write would make now. It writes nothing.
func (s *Settings) Check() error {
	target := s.path(s.Output)
	has, err := os.ReadFile(target)
	if err != nil {
		return err
	}
	page, err := s.make(cargoAbout)
	if err != nil {
		return err
	}
	if tidy(string(has)) != page {
		return fmt.Errorf("%s is out of date; run right-package notices without --check", target)
	}
	return nil
}

type maker func(folder string, args []string) (string, error)

func (s *Settings) make(run maker) (string, error) {
	var pages, inputs []string
	seen := map[string]bool{}
	for _, m := range s.Manifests {
		lock, err := s.lockOf(m)
		if err != nil {
			return "", err
		}
		page, err := run(s.folder, s.args(m))
		if err != nil {
			return "", fmt.Errorf("%s: %w", m.Path, err)
		}
		if strings.TrimSpace(page) == "" {
			return "", fmt.Errorf("%s: cargo-about wrote an empty page", m.Path)
		}
		pages = append(pages, tidy(page))
		if seen[lock] {
			continue
		}
		seen[lock] = true
		text, err := os.ReadFile(lock)
		if err != nil {
			return "", err
		}
		name, err := filepath.Rel(s.repository, lock)
		if err != nil {
			return "", err
		}
		inputs = append(inputs, filepath.ToSlash(name)+" deps-sha256="+crates(string(text)))
	}
	line := "<p>Build provenance: " + html.EscapeString(s.Product) + "; inputs: " + html.EscapeString(strings.Join(inputs, ", ")) +
		"; generated-by=right-package notices</p>\n"
	page := s.join(pages)
	if end := bodyEnd.FindStringIndex(page); end != nil {
		return tidy(page[:end[0]] + line + page[end[0]:]), nil
	}
	return tidy(page + line), nil
}

func (s *Settings) args(m Manifest) []string {
	args := []string{"generate", "--frozen", "--fail", "--manifest-path", s.path(m.Path)}
	config := m.Config
	if config == "" {
		config = s.Config
	}
	if config != "" {
		args = append(args, "--config", s.path(config))
	}
	if s.AllFeatures {
		args = append(args, "--all-features")
	} else if len(s.Features) > 0 {
		args = append(args, "--features", strings.Join(s.Features, ","))
	}
	return append(args, s.path(s.Template))
}

// lockOf is the Cargo.lock at or above a manifest, inside the repository.
func (s *Settings) lockOf(m Manifest) (string, error) {
	for current := filepath.Dir(s.path(m.Path)); ; current = filepath.Dir(current) {
		lock := filepath.Join(current, "Cargo.lock")
		if _, err := os.Stat(lock); err == nil {
			return lock, nil
		}
		if current == s.repository || filepath.Dir(current) == current {
			return "", fmt.Errorf("no Cargo.lock at or above %s", m.Path)
		}
	}
}

var (
	body    = regexp.MustCompile(`(?is)^(.*?<body\b[^>]*>)(.*?)(</body>.*)$`)
	bodyEnd = regexp.MustCompile(`(?i)</body>`)
)

func (s *Settings) join(pages []string) string {
	if len(pages) == 1 && s.Manifests[0].Label == "" {
		return pages[0]
	}
	head, tail := "", ""
	var parts []string
	for i, page := range pages {
		inner := page
		if found := body.FindStringSubmatch(page); found != nil {
			inner = found[2]
			if i == 0 {
				head, tail = found[1], found[3]
			}
		}
		label := html.EscapeString(s.Manifests[i].Label)
		parts = append(parts, `<section data-cargo-manifest="`+label+`">`+"\n<h2>"+label+"</h2>\n"+strings.TrimSpace(inner)+"\n</section>")
	}
	return head + "\n" + strings.Join(parts, "\n") + "\n" + tail
}

func tidy(text string) string {
	return strings.TrimRight(strings.ReplaceAll(text, "\r\n", "\n"), " \t\r\n") + "\n"
}

var (
	packages = regexp.MustCompile(`(?m)^\[\[package\]\]\s*$`)
	fields   = regexp.MustCompile(`(?m)^(name|version|source|checksum)\s*=\s*"([^"]*)"`)
)

// crates is the SHA-256 of the crates of a Cargo.lock that come from outside the repository. The app's own version is not
// in it, so a new app version alone leaves the page as it is.
func crates(lock string) string {
	lock = strings.ReplaceAll(lock, "\r\n", "\n")
	var rows []string
	for _, at := range packages.FindAllStringIndex(lock, -1) {
		block := lock[at[0]:]
		if end := strings.Index(block[1:], "\n["); end >= 0 {
			block = block[:end+1]
		}
		has := map[string]string{}
		for _, found := range fields.FindAllStringSubmatch(block, -1) {
			if _, twice := has[found[1]]; !twice {
				has[found[1]] = found[2]
			}
		}
		if has["source"] != "" {
			rows = append(rows, has["name"]+"\x00"+has["version"]+"\x00"+has["source"]+"\x00"+has["checksum"])
		}
	}
	sort.Strings(rows)
	sum := sha256.Sum256([]byte("cargo-third-party/1\n" + strings.Join(rows, "\n") + "\n"))
	return hex.EncodeToString(sum[:])
}

// cargoAbout writes to a file and not to its output, which it refuses under PowerShell.
func cargoAbout(folder string, args []string) (string, error) {
	private, err := os.MkdirTemp("", "right-notices-")
	if err != nil {
		return "", err
	}
	defer os.RemoveAll(private)
	page := filepath.Join(private, "page.html")
	last := len(args) - 1
	command := exec.Command("cargo-about", append(append([]string{}, args[:last]...), "--output-file", page, args[last])...)
	command.Dir = folder
	quiet(command)
	said, err := command.CombinedOutput()
	if errors.Is(err, exec.ErrNotFound) {
		return "", errors.New("cargo-about is not installed on this machine")
	}
	if err != nil {
		return "", fmt.Errorf("cargo-about: %w\n%s", err, strings.TrimSpace(string(said)))
	}
	text, err := os.ReadFile(page)
	return string(text), err
}
