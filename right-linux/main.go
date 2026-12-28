// right-linux packs a command-line program for Linux: a .tar.gz with the program, an install script that needs nothing but a shell,
// the licence and a short readme, and a .sha256 beside it.
package main

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	_ "embed"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"
	"text/template"
	"time"
)

// Settings holds the app's names and sentences. Its paths start from the folder the file is in.
type Settings struct {
	Name        string `json:"name"`
	Title       string `json:"title"`
	Kept        string `json:"kept"` // what an uninstall says it left alone
	Next        string `json:"next"` // the command to run first
	Docs        string `json:"docs"`
	Completions bool   `json:"completions"` // the program answers "completion bash", "zsh" and "fish"
	License     string `json:"license"`
	Out         string `json:"out"`
}

//go:embed install.sh.tmpl
var installScript string

const readme = `{{.Title}} {{.Version}} for Linux ({{.Arch}})

Install for your user (no root; ~/.local/bin):   ./install.sh
Install for every user (root; /usr/local/bin):   sudo ./install.sh --system
Uninstall:                                       ./install.sh --uninstall
                                                 (or: sudo ./install.sh --system --uninstall)

Folders you have linked elsewhere are followed when you own the target; --system and root follow no link.
{{if or .Next .Docs}}
{{if .Next}}Then run: {{.Next}}
{{end}}{{if .Docs}}Docs: {{.Docs}}
{{end}}{{end}}`

var (
	programName  = regexp.MustCompile(`^[a-z0-9][a-z0-9._-]{0,60}$`)
	versionText  = regexp.MustCompile(`^\d+\.\d+\.\d+([-+][0-9A-Za-z.-]+)?$`)
	oddCharacter = regexp.MustCompile(`[\x00-\x1f\x7f]`)
)

func main() {
	out := flag.String("out", "", "the folder for the package, instead of the one in the settings")
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "right-linux [--out FOLDER] installer.json PROGRAM")
		flag.PrintDefaults()
	}
	flag.Parse()
	if flag.NArg() != 2 {
		flag.Usage()
		os.Exit(2)
	}
	path, err := pack(flag.Arg(0), flag.Arg(1), *out)
	if err != nil {
		fmt.Fprintln(os.Stderr, "right-linux:", err)
		os.Exit(1)
	}
	fmt.Println(path)
}

func read(path string) (*Settings, error) {
	content, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	s := &Settings{}
	decoder := json.NewDecoder(bytes.NewReader(content))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(s); err != nil {
		return nil, fmt.Errorf("%s: %w", filepath.Base(path), err)
	}
	if !programName.MatchString(s.Name) || s.License == "" {
		return nil, fmt.Errorf("%s: it needs a lower-case program name and a license file", filepath.Base(path))
	}
	if s.Title == "" {
		s.Title = s.Name
	}
	// Each goes into a shell script, some into its comments and texts, where a new line would become a command.
	for _, text := range []string{s.Title, s.Kept, s.Next, s.Docs} {
		if oddCharacter.MatchString(text) {
			return nil, fmt.Errorf("%s: every text must be one line", filepath.Base(path))
		}
	}
	return s, nil
}

func render(text string, values any) ([]byte, error) {
	quote := func(value string) string { return "'" + strings.ReplaceAll(value, "'", `'\''`) + "'" }
	parsed, err := template.New("").Funcs(template.FuncMap{"quote": quote}).Parse(text)
	if err != nil {
		return nil, err
	}
	var made bytes.Buffer
	err = parsed.Execute(&made, values)
	return made.Bytes(), err
}

func pack(settings, program, out string) (string, error) {
	if runtime.GOOS != "linux" {
		return "", errors.New("the Linux package is made on Linux")
	}
	s, err := read(settings)
	if err != nil {
		return "", err
	}
	beside := filepath.Dir(settings)
	if out == "" {
		if s.Out == "" {
			return "", errors.New("name the folder with --out, or as out in the settings")
		}
		out = filepath.Join(beside, s.Out)
	}
	if program, err = filepath.Abs(program); err != nil {
		return "", err
	}
	said, err := exec.Command(program, "--version").Output()
	words := strings.Fields(string(said))
	if err != nil || len(words) < 2 || !versionText.MatchString(words[1]) {
		return "", fmt.Errorf("%s --version did not answer with its name and version", program)
	}
	arch, known := map[string]string{"amd64": "x86_64", "arm64": "aarch64"}[runtime.GOARCH]
	if !known {
		return "", fmt.Errorf("no package for %s", runtime.GOARCH)
	}
	script, err := render(installScript, s)
	if err != nil {
		return "", err
	}
	about, err := render(readme, struct {
		*Settings
		Version, Arch string
	}{s, words[1], arch})
	if err != nil {
		return "", err
	}
	binary, err := os.ReadFile(program)
	if err != nil {
		return "", err
	}
	license, err := os.ReadFile(filepath.Join(beside, s.License))
	if err != nil {
		return "", err
	}
	folder := fmt.Sprintf("%s-%s-linux-%s", s.Name, words[1], arch)
	packed, err := archive(folder, []entry{{"bin/" + s.Name, 0o755, binary}, {"install.sh", 0o755, script}, {"LICENSE", 0o644, license}, {"README.txt", 0o644, about}})
	if err != nil {
		return "", err
	}
	if err := os.MkdirAll(out, 0o755); err != nil {
		return "", err
	}
	path := filepath.Join(out, folder+".tar.gz")
	if err := os.WriteFile(path, packed, 0o644); err != nil {
		return "", err
	}
	return path, os.WriteFile(path+".sha256", fmt.Appendf(nil, "%x  %s\n", sha256.Sum256(packed), filepath.Base(path)), 0o644)
}

type entry struct {
	name    string
	mode    int64
	content []byte
}

func archive(folder string, entries []entry) ([]byte, error) {
	var packed bytes.Buffer
	zipped := gzip.NewWriter(&packed)
	files := tar.NewWriter(zipped)
	now := time.Now().Truncate(time.Second)
	for _, name := range []string{"", "bin/"} {
		if err := files.WriteHeader(&tar.Header{Typeflag: tar.TypeDir, Name: folder + "/" + name, Mode: 0o755, ModTime: now}); err != nil {
			return nil, err
		}
	}
	for _, e := range entries {
		if err := files.WriteHeader(&tar.Header{Typeflag: tar.TypeReg, Name: folder + "/" + e.name, Mode: e.mode, Size: int64(len(e.content)), ModTime: now}); err != nil {
			return nil, err
		}
		if _, err := files.Write(e.content); err != nil {
			return nil, err
		}
	}
	if err := errors.Join(files.Close(), zipped.Close()); err != nil {
		return nil, err
	}
	return packed.Bytes(), nil
}
