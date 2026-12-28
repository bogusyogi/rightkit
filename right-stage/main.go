// Command right-stage puts the files an app bundles, but does not build, where its build expects them.
//
// Every download is pinned: a file whose SHA-256 is not the one written down is refused and never reaches the app.
package main

import (
	"archive/tar"
	"archive/zip"
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"runtime"
	"slices"
	"strings"
	"time"
)

// Config is an app's right-stage.json. Its paths are relative to that file and stay inside its folder.
type Config struct {
	Clear    []string  `json:"clear"` // folders emptied first, so nothing from an earlier build is packed
	Files    []File    `json:"files"`
	Lists    []List    `json:"lists"`
	Helpers  []Helper  `json:"helpers"`  // built only on a Mac
	Identity *Identity `json:"identity"` // made only on Windows
}

var errNotPinned = errors.New("not the pinned")

// File is one file to place: downloaded from URL, or copied from From, which is already in the repository.
type File struct {
	Systems    []string `json:"systems"` // macos, windows, linux; empty is all of them
	To         string   `json:"to"`
	From       string   `json:"from"`
	URL        string   `json:"url"`
	SHA256     string   `json:"sha256"`     // of the download; with a member, one that was packed again may differ
	Member     string   `json:"member"`     // its name inside the downloaded .tar.gz, .tgz, .zip or .nupkg
	FileSHA256 string   `json:"fileSha256"` // of that member
	Folder     string   `json:"folder"`     // instead of member: everything in this folder of the archive goes into to
	Executable bool     `json:"executable"`
}

// List is a JSON file that names every other file in its folder with its size and SHA-256.
type List struct {
	Systems []string       `json:"systems"`
	To      string         `json:"to"`
	Fields  map[string]any `json:"fields"` // written before the files
}

var digest = regexp.MustCompile(`^[0-9a-f]{64}$`)

const largest = 1 << 30

func main() {
	if len(os.Args) != 2 || strings.HasPrefix(os.Args[1], "-") {
		fmt.Fprintln(os.Stderr, "usage: right-stage right-stage.json")
		os.Exit(2)
	}
	cache, err := os.UserCacheDir()
	if err == nil {
		s := stager{system: map[string]string{"darwin": "macos"}[runtime.GOOS], cache: filepath.Join(cache, "right-stage"), client: &http.Client{Timeout: 10 * time.Minute}}
		if s.system == "" {
			s.system = runtime.GOOS
		}
		err = s.run(os.Args[1])
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "right-stage:", err)
		os.Exit(1)
	}
}

type stager struct {
	system, cache string
	client        *http.Client
}

func readConfig(path string) (*Config, error) {
	file, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	decoder := json.NewDecoder(file)
	decoder.DisallowUnknownFields()
	var c Config
	if err := decoder.Decode(&c); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	if err := decoder.Decode(new(any)); !errors.Is(err, io.EOF) {
		return nil, fmt.Errorf("%s: has text after the settings", path)
	}
	inside := func(name string) bool { return name != "." && filepath.IsLocal(filepath.FromSlash(name)) }
	known := func(systems []string) bool {
		return !slices.ContainsFunc(systems, func(s string) bool { return s != "macos" && s != "windows" && s != "linux" })
	}
	for _, folder := range c.Clear {
		if !inside(folder) {
			return nil, fmt.Errorf("%s: clear: %q is not a folder below this file", path, folder)
		}
	}
	for _, f := range c.Files {
		var problem string
		switch {
		case !inside(f.To):
			problem = "is not a place below this file"
		case !known(f.Systems):
			problem = "names an unknown system"
		case (f.From == "") == (f.URL == ""):
			problem = "needs either from or url"
		case f.From != "" && (!inside(f.From) || f.SHA256+f.Member+f.FileSHA256+f.Folder != ""):
			problem = "from is a file below this one, and takes no hash, member or folder"
		case f.URL != "" && (!strings.HasPrefix(f.URL, "https://") || !digest.MatchString(f.SHA256)):
			problem = "needs an https address and the download's sha256"
		case (f.Member != "") != (f.FileSHA256 != "") || f.FileSHA256 != "" && !digest.MatchString(f.FileSHA256):
			problem = "member and fileSha256 go together"
		case f.Folder != "" && f.Member != "":
			problem = "takes a member or a folder, not both"
		}
		if problem != "" {
			return nil, fmt.Errorf("%s: %q %s", path, f.To, problem)
		}
	}
	for _, l := range c.Lists {
		if !inside(l.To) || !known(l.Systems) || l.Fields["files"] != nil {
			return nil, fmt.Errorf("%s: the list %q needs a place below this file, known systems and no field called files", path, l.To)
		}
	}
	for _, h := range c.Helpers {
		if problem := h.problem(inside); problem != "" {
			return nil, fmt.Errorf("%s: the helper %q %s", path, h.To, problem)
		}
	}
	if c.Identity != nil {
		if problem := c.Identity.problem(inside); problem != "" {
			return nil, fmt.Errorf("%s: the identity %s", path, problem)
		}
	}
	return &c, nil
}

func (s stager) run(path string) error {
	c, err := readConfig(path)
	if err != nil {
		return err
	}
	root := filepath.Dir(path)
	here := func(systems []string) bool { return len(systems) == 0 || slices.Contains(systems, s.system) }
	at := func(name string) string { return filepath.Join(root, filepath.FromSlash(name)) }
	for _, folder := range c.Clear {
		if err := errors.Join(os.RemoveAll(at(folder)), os.MkdirAll(at(folder), 0o755)); err != nil {
			return err
		}
	}
	placed := map[string]bool{}
	for _, f := range c.Files {
		if !here(f.Systems) {
			continue
		}
		if placed[f.To] {
			return fmt.Errorf("%s: %q is placed twice", path, f.To)
		}
		placed[f.To] = true
		if err := s.place(f, at(f.From), at(f.To)); err != nil {
			return fmt.Errorf("%s: %w", f.To, err)
		}
		fmt.Println("placed", f.To)
	}
	for _, l := range c.Lists {
		if here(l.Systems) {
			if err := writeList(at(l.To), l.Fields); err != nil {
				return fmt.Errorf("%s: %w", l.To, err)
			}
			fmt.Println("listed", l.To)
		}
	}
	if c.Identity != nil && s.system == "windows" {
		if err := c.Identity.build(root); err != nil {
			return fmt.Errorf("%s: %w", c.Identity.To, err)
		}
		fmt.Println("made", c.Identity.To)
	}
	for _, h := range c.Helpers {
		if s.system == "macos" {
			if err := h.build(root); err != nil {
				return fmt.Errorf("%s: %w", h.To, err)
			}
			fmt.Println("built", h.To)
		}
	}
	return nil
}

func (s stager) place(f File, from, to string) error {
	mode := fs.FileMode(0o644)
	if f.Executable {
		mode = 0o755
	}
	if f.URL != "" {
		var err error
		from, err = s.download(f.URL, f.SHA256)
		if errors.Is(err, errNotPinned) && f.Member != "" {
			from, err = s.repacked(f)
			if err == nil {
				f.Member = "" // from is the member itself
				f.SHA256 = f.FileSHA256
			}
		}
		if err != nil {
			return err
		}
	}
	if f.Folder != "" {
		return placeFolder(f, from, to, mode)
	}
	if f.Member == "" {
		file, err := os.Open(from)
		if err != nil {
			return err
		}
		defer file.Close()
		return write(to, file, f.SHA256, mode)
	}
	return placeMember(f, from, to, mode)
}

func placeMember(f File, from, to string, mode fs.FileMode) error {
	found := 0
	err := members(from, func(name string, content io.Reader) error {
		if name != f.Member {
			return nil
		}
		found++
		return write(to, content, f.FileSHA256, mode)
	})
	if err == nil && found != 1 {
		err = fmt.Errorf("%s has %d files called %s", f.URL, found, f.Member)
	}
	return err
}

// placeFolder needs no hash for each file: the one of the download covers them.
func placeFolder(f File, from, to string, mode fs.FileMode) error {
	found := false
	err := members(from, func(name string, content io.Reader) error {
		name, inside := strings.CutPrefix(name, strings.TrimSuffix(f.Folder, "/")+"/")
		if !inside {
			return nil
		}
		if !filepath.IsLocal(filepath.FromSlash(name)) {
			return fmt.Errorf("%s has a file that would land outside %s: %s", f.URL, f.To, name)
		}
		found = true
		return write(filepath.Join(to, filepath.FromSlash(name)), content, "", mode)
	})
	if err == nil && !found {
		err = fmt.Errorf("%s has nothing in %s", f.URL, f.Folder)
	}
	return err
}

// download keeps each file under its own hash, so it is fetched once and checked every time it is used.
func (s stager) download(address, sum string) (string, error) {
	kept := filepath.Join(s.cache, sum)
	if have, err := hash(kept); err == nil && have == sum {
		return kept, nil
	}
	return kept, s.fetch(address, kept, sum)
}

func (s stager) fetch(address, to, sum string) error {
	response, err := s.client.Get(address)
	if err != nil {
		return err
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return fmt.Errorf("%s answered %s", address, response.Status)
	}
	return write(to, response.Body, sum, 0o644)
}

// repacked is for a site that packs its download again, so that the archive's hash changes and the file in it does not. The file's own hash
// decides. The file is kept under that hash. An installer is not opened this way: 7-Zip gets only a download that is the pinned one.
func (s stager) repacked(f File) (string, error) {
	kept := filepath.Join(s.cache, f.FileSHA256)
	if have, err := hash(kept); err == nil && have == f.FileSHA256 {
		return kept, nil
	}
	folder, err := os.MkdirTemp("", "right-stage-")
	if err != nil {
		return "", err
	}
	defer os.RemoveAll(folder)
	archive := filepath.Join(folder, "archive")
	if err := s.fetch(f.URL, archive, ""); err != nil {
		return "", err
	}
	file, err := os.Open(archive)
	if err != nil {
		return "", err
	}
	start := make([]byte, 2)
	_, err = io.ReadFull(file, start)
	if err = errors.Join(err, file.Close()); err != nil {
		return "", err
	}
	if string(start) == "MZ" {
		return "", errors.New("the download is an installer and not the pinned one, so it is not opened")
	}
	if err := placeMember(f, archive, kept, 0o644); err != nil {
		return "", fmt.Errorf("the download is not the pinned one, and neither is what is in it: %w", err)
	}
	fmt.Printf("%s was packed again: its archive is not the pinned one, but %s in it is\n", f.URL, f.Member)
	return kept, nil
}

// installerMembers opens a Windows installer with 7-Zip. The installer itself is never run.
func installerMembers(path string, each func(string, io.Reader) error) error {
	folder, err := os.MkdirTemp("", "right-stage-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(folder)
	for _, name := range []string{"7zz", "7z", "7za", `C:\Program Files\7-Zip\7z.exe`} {
		tool, err := exec.LookPath(name)
		if err != nil {
			continue
		}
		if said, err := exec.Command(tool, "x", "-y", "-o"+folder, "--", path).CombinedOutput(); err != nil {
			return fmt.Errorf("7-Zip cannot open the installer: %s", bytes.TrimSpace(said))
		}
		return filepath.WalkDir(folder, func(path string, entry fs.DirEntry, err error) error {
			if err != nil || !entry.Type().IsRegular() {
				return err
			}
			inside, err := filepath.Rel(folder, path)
			if err != nil {
				return err
			}
			content, err := os.Open(path)
			if err != nil {
				return err
			}
			defer content.Close()
			return each(filepath.ToSlash(inside), content)
		})
	}
	return errors.New("the download is a Windows installer, and 7-Zip is needed to open it")
}

// members calls each for every plain file of an archive, told apart by its first bytes.
func members(path string, each func(string, io.Reader) error) error {
	file, err := os.Open(path)
	if err != nil {
		return err
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return err
	}
	if packed, err := zip.NewReader(file, info.Size()); err == nil {
		for _, one := range packed.File {
			if !one.Mode().IsRegular() {
				continue
			}
			content, err := one.Open()
			if err != nil {
				return err
			}
			if err := errors.Join(each(one.Name, content), content.Close()); err != nil {
				return err
			}
		}
		return nil
	}
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return err
	}
	if start := make([]byte, 2); info.Size() > 2 {
		if _, err := file.ReadAt(start, 0); err != nil {
			return err
		}
		if string(start) == "MZ" {
			return installerMembers(path, each)
		}
	}
	unzipped, err := gzip.NewReader(file)
	if err != nil {
		return errors.New("the download is neither a zip nor a tar.gz")
	}
	for packed := tar.NewReader(unzipped); ; {
		one, err := packed.Next()
		if errors.Is(err, io.EOF) {
			return nil
		}
		if err == nil && one.Typeflag == tar.TypeReg {
			err = each(strings.TrimPrefix(one.Name, "./"), packed)
		}
		if err != nil {
			return err
		}
	}
}

// write puts a file in place only once it is whole and, when sum is given, is the file that was asked for.
func write(to string, content io.Reader, sum string, mode fs.FileMode) error {
	if err := os.MkdirAll(filepath.Dir(to), 0o755); err != nil {
		return err
	}
	part, err := os.CreateTemp(filepath.Dir(to), ".right-stage-*")
	if err != nil {
		return err
	}
	defer os.Remove(part.Name())
	seen := sha256.New()
	size, err := io.Copy(io.MultiWriter(part, seen), io.LimitReader(content, largest+1))
	if err = errors.Join(err, part.Close()); err != nil {
		return err
	}
	if size > largest {
		return errors.New("is larger than 1 GiB")
	}
	if got := fmt.Sprintf("%x", seen.Sum(nil)); sum != "" && got != sum {
		return fmt.Errorf("has the SHA-256 %s, %w %s", got, errNotPinned, sum)
	}
	return errors.Join(os.Chmod(part.Name(), mode), os.Rename(part.Name(), to))
}

func hash(path string) (string, error) {
	file, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer file.Close()
	seen := sha256.New()
	_, err = io.Copy(seen, file)
	return fmt.Sprintf("%x", seen.Sum(nil)), err
}

func writeList(to string, fields map[string]any) error {
	type entry struct {
		Path   string `json:"path"`
		SHA256 string `json:"sha256"`
		Bytes  int64  `json:"bytes"`
	}
	files := []entry{}
	err := filepath.WalkDir(filepath.Dir(to), func(path string, item fs.DirEntry, err error) error {
		if err != nil || item.IsDir() || path == to {
			return err
		}
		if !item.Type().IsRegular() {
			return fmt.Errorf("%s is not a plain file", path)
		}
		info, err := item.Info()
		if err != nil {
			return err
		}
		name, err := filepath.Rel(filepath.Dir(to), path)
		if err != nil {
			return err
		}
		sum, err := hash(path)
		files = append(files, entry{filepath.ToSlash(name), sum, info.Size()})
		return err
	})
	if err != nil {
		return err
	}
	if len(files) == 0 {
		return errors.New("its folder has no files to list")
	}
	list := map[string]any{"files": files}
	for name, value := range fields {
		list[name] = value
	}
	text, err := json.MarshalIndent(list, "", "  ")
	if err != nil {
		return err
	}
	return write(to, strings.NewReader(string(text)+"\n"), "", 0o644)
}
