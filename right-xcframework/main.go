// right-xcframework builds an app's Rust library for iPhones into an .xcframework, and says whether a committed one is still made
// from today's sources. The sources are read, hashed and written down in the framework, so the check needs no compiler.
package main

import (
	"bufio"
	"bytes"
	"cmp"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

type Config struct {
	Root              string   `json:"root"` // the folder all other names start from, relative to this file
	Crate             string   `json:"crate"`
	Package           string   `json:"package"`
	Features          []string `json:"features"`
	Targets           []string `json:"targets"`
	Out               string   `json:"out"`
	Headers           []string `json:"headers"`
	DependencyHeaders []struct {
		Package string `json:"package"`
		File    string `json:"file"`
	} `json:"dependencyHeaders"` // headers that a crate it depends on ships
	RequireSymbols  []string `json:"requireSymbols"`
	Sources         []string `json:"sources"`
	OptionalSources []string `json:"optionalSources"`
	Receipt         struct {
		File    string `json:"file"`
		Product string `json:"product"`
	} `json:"receipt"`
	Env map[string]string `json:"env"`
}

type receipt struct {
	Schema         int               `json:"schema"`
	Product        string            `json:"product"`
	Algorithm      string            `json:"sourceHashAlgorithm"`
	SourceHash     string            `json:"sourceHash"`
	SourceFiles    []string          `json:"sourceFiles"`
	ArtifactHashes map[string]string `json:"artifactHashes"`
	GitRevision    string            `json:"gitRevision"`
	BuiltAt        string            `json:"builtAtUTC"`
}

func main() {
	check := flag.Bool("check", false, "only say whether the framework is made from today's sources")
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "right-xcframework [--check] settings.json")
		flag.PrintDefaults()
	}
	flag.Parse()
	if flag.NArg() != 1 {
		flag.Usage()
		os.Exit(2)
	}
	c, err := readConfig(flag.Arg(0))
	if err == nil && !*check {
		err = c.build()
	}
	if err == nil {
		err = c.check()
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "right-xcframework:", err)
		os.Exit(1)
	}
	fmt.Println("right-xcframework:", c.Out, "is made from today's sources")
}

func readConfig(path string) (*Config, error) {
	text, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	decoder := json.NewDecoder(bytes.NewReader(text))
	decoder.DisallowUnknownFields()
	var c Config
	if err := decoder.Decode(&c); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	if c.Root, err = filepath.Abs(filepath.Join(filepath.Dir(path), filepath.FromSlash(c.Root))); err != nil {
		return nil, err
	}
	names := slices.Concat([]string{c.Crate, c.Out}, c.Headers, c.Sources, c.OptionalSources)
	switch {
	case slices.ContainsFunc(names, func(n string) bool { return !filepath.IsLocal(filepath.FromSlash(n)) }):
		err = errors.New("crate, out, headers and sources must be below root")
	case !strings.HasSuffix(c.Out, ".xcframework"):
		err = errors.New("out must end in .xcframework")
	case len(c.Sources) == 0 || len(c.Headers)+len(c.DependencyHeaders) == 0:
		err = errors.New("needs sources and headers")
	case c.Receipt.Product == "" || !filepath.IsLocal(c.Receipt.File) || filepath.Base(c.Receipt.File) != c.Receipt.File:
		err = errors.New("needs receipt: a file name inside the framework, and a product")
	case len(c.Targets) == 0 || slices.ContainsFunc(c.Targets, func(t string) bool { return t != "aarch64-apple-ios" && t != "aarch64-apple-ios-sim" }):
		err = errors.New("targets are aarch64-apple-ios and aarch64-apple-ios-sim")
	}
	if err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	return &c, nil
}

func (c *Config) at(name string) string { return filepath.Join(c.Root, filepath.FromSlash(name)) }

// sources hashes every source file with its name, each with its length in front, so no two sets of files give the same hash.
func (c *Config) sources() (hash string, names []string, err error) {
	for i, source := range slices.Concat(c.Sources, c.OptionalSources) {
		err := filepath.WalkDir(c.at(source), func(path string, item fs.DirEntry, err error) error {
			if err != nil || item.IsDir() {
				return err
			}
			name, err := filepath.Rel(c.Root, path)
			names = append(names, filepath.ToSlash(name))
			return err
		})
		if err != nil && !(i >= len(c.Sources) && errors.Is(err, fs.ErrNotExist)) {
			return "", nil, err
		}
	}
	slices.SortFunc(names, func(a, b string) int { return slices.Compare(strings.Split(a, "/"), strings.Split(b, "/")) })
	all := sha256.New()
	for _, name := range names {
		content, err := os.ReadFile(c.at(name))
		if err != nil {
			return "", nil, err
		}
		for _, part := range [][]byte{[]byte(name), content} {
			binary.Write(all, binary.BigEndian, uint64(len(part)))
			all.Write(part)
		}
	}
	return hex.EncodeToString(all.Sum(nil)), names, nil
}

func (c *Config) check() error {
	text, err := os.ReadFile(filepath.Join(c.at(c.Out), c.Receipt.File))
	if err != nil {
		return err
	}
	var r receipt
	if err := json.Unmarshal(text, &r); err != nil {
		return fmt.Errorf("%s: %w", c.Receipt.File, err)
	}
	now, _, err := c.sources()
	if err != nil {
		return err
	}
	if r.SourceHash != now {
		return fmt.Errorf("%s is made from older sources (%s, now %s): build it again", c.Out, r.SourceHash, now)
	}
	return nil
}

func (c *Config) output(name string, args ...string) (string, error) {
	var out bytes.Buffer
	command := exec.Command(name, args...)
	command.Dir, command.Stdout, command.Stderr, command.Env = c.at(c.Crate), &out, os.Stderr, os.Environ()
	for key, value := range c.Env {
		command.Env = append(command.Env, key+"="+value)
	}
	if err := command.Run(); err != nil {
		return "", fmt.Errorf("%s %s: %w", name, args[0], err)
	}
	return out.String(), nil
}

func (c *Config) build() error {
	if os.Getenv("CARGO_TARGET_DIR") == "" {
		return errors.New("Rust is compiled through Gate: run this as a step of the app's .gate.toml")
	}
	hash, names, err := c.sources()
	if err != nil {
		return err
	}
	stage, err := os.MkdirTemp(filepath.Dir(c.at(c.Out)), ".right-xcframework-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(stage)
	headers := filepath.Join(stage, "Headers")
	if err := c.collectHeaders(headers); err != nil {
		return err
	}
	made := filepath.Join(stage, filepath.Base(c.Out))
	create := []string{"-create-xcframework"}
	var library string
	for _, target := range c.Targets {
		if library, err = c.compile(target); err != nil {
			return err
		}
		create = append(create, "-library", library, "-headers", headers)
	}
	if _, err := c.output("xcodebuild", append(create, "-output", made)...); err != nil {
		return err
	}
	r := receipt{Schema: 1, Product: c.Receipt.Product, Algorithm: "sha256-length-prefixed-relative-path-and-bytes",
		SourceHash: hash, SourceFiles: names, ArtifactHashes: map[string]string{}, BuiltAt: time.Now().UTC().Format(time.RFC3339)}
	slicesMade, _ := filepath.Glob(filepath.Join(made, "*", filepath.Base(library)))
	if len(slicesMade) != len(c.Targets) {
		return fmt.Errorf("the framework holds %d libraries, not %d", len(slicesMade), len(c.Targets))
	}
	for _, path := range slicesMade {
		content, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		sum := sha256.Sum256(content)
		r.ArtifactHashes[filepath.Base(filepath.Dir(path))] = hex.EncodeToString(sum[:])
	}
	revision, err := c.output("git", "rev-parse", "HEAD")
	if err != nil {
		return err
	}
	r.GitRevision = strings.TrimSpace(revision)
	text, err := json.MarshalIndent(r, "", "  ")
	if err != nil {
		return err
	}
	return errors.Join(os.WriteFile(filepath.Join(made, c.Receipt.File), append(text, '\n'), 0o644),
		os.RemoveAll(c.at(c.Out)), os.Rename(made, c.at(c.Out)))
}

// compile builds the static library for one target, and checks that it offers what the app calls.
func (c *Config) compile(target string) (string, error) {
	args := []string{"build", "--release", "--locked", "--lib", "--target", target, "--message-format=json-render-diagnostics"}
	if c.Package != "" {
		args = append(args, "-p", c.Package)
	}
	if len(c.Features) > 0 {
		args = append(args, "--features", strings.Join(c.Features, ","))
	}
	said, err := c.output("cargo", args...)
	if err != nil {
		return "", err
	}
	want := strings.ReplaceAll(cmp.Or(c.Package, filepath.Base(c.Crate)), "-", "_")
	var library string
	lines := bufio.NewScanner(strings.NewReader(said))
	lines.Buffer(nil, 64<<20)
	for lines.Scan() {
		var m struct {
			Target    struct{ Name string }
			Filenames []string
		}
		if json.Unmarshal(lines.Bytes(), &m) == nil && strings.ReplaceAll(m.Target.Name, "-", "_") == want {
			for _, file := range m.Filenames {
				if strings.HasSuffix(file, ".a") {
					library = file
				}
			}
		}
	}
	if err := lines.Err(); err != nil || library == "" {
		return "", fmt.Errorf("%s made no static library for %s (crate-type staticlib): %v", want, target, err)
	}
	// Rust's LLVM is newer than Xcode's, whose nm fails on the bitcode Rust ships in its standard library.
	listed, err := c.output("nm", "-gU", "--no-llvm-bc", library)
	if err != nil {
		return "", err
	}
	offers := map[string]bool{}
	for line := range strings.Lines(listed) {
		if words := strings.Fields(line); len(words) > 0 {
			offers[words[len(words)-1]] = true
		}
	}
	for _, symbol := range c.RequireSymbols {
		if !offers["_"+symbol] {
			return "", fmt.Errorf("%s does not offer %s", library, symbol)
		}
	}
	return library, nil
}

func (c *Config) collectHeaders(to string) error {
	var from []string
	for _, header := range c.Headers {
		from = append(from, c.at(header))
	}
	if len(c.DependencyHeaders) > 0 {
		said, err := c.output("cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", c.Targets[0])
		if err != nil {
			return err
		}
		var all struct {
			Packages []struct {
				Name string
				Path string `json:"manifest_path"`
			}
		}
		if err := json.Unmarshal([]byte(said), &all); err != nil {
			return err
		}
		for _, header := range c.DependencyHeaders {
			i := slices.IndexFunc(all.Packages, func(p struct {
				Name string
				Path string `json:"manifest_path"`
			}) bool {
				return p.Name == header.Package
			})
			if i < 0 {
				return fmt.Errorf("%s does not depend on %s", c.Crate, header.Package)
			}
			from = append(from, filepath.Join(filepath.Dir(all.Packages[i].Path), filepath.FromSlash(header.File)))
		}
	}
	if err := os.MkdirAll(to, 0o755); err != nil {
		return err
	}
	for _, header := range from {
		content, err := os.ReadFile(header)
		if err = errors.Join(err, os.WriteFile(filepath.Join(to, filepath.Base(header)), content, 0o644)); err != nil {
			return err
		}
	}
	return nil
}
