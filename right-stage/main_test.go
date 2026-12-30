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
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func sum(b []byte) string { return fmt.Sprintf("%x", sha256.Sum256(b)) }

func tarball(t *testing.T, name, content string) []byte {
	t.Helper()
	var out bytes.Buffer
	z := gzip.NewWriter(&out)
	w := tar.NewWriter(z)
	if err := w.WriteHeader(&tar.Header{Name: name, Mode: 0o755, Size: int64(len(content)), Typeflag: tar.TypeReg}); err != nil {
		t.Fatal(err)
	}
	if _, err := w.Write([]byte(content)); err != nil {
		t.Fatal(err)
	}
	if err := w.Close(); err != nil {
		t.Fatal(err)
	}
	if err := z.Close(); err != nil {
		t.Fatal(err)
	}
	return out.Bytes()
}

func zipped(t *testing.T, name, content string) []byte {
	t.Helper()
	var out bytes.Buffer
	z := zip.NewWriter(&out)
	w, err := z.Create(name)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := w.Write([]byte(content)); err != nil {
		t.Fatal(err)
	}
	if err := z.Close(); err != nil {
		t.Fatal(err)
	}
	return out.Bytes()
}

// setup serves the downloads over https and writes the settings into an app folder.
func setup(t *testing.T, served map[string][]byte, config func(base string) string) (s stager, app string, asked *int) {
	t.Helper()
	asked = new(int)
	server := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		*asked++
		if body, ok := served[r.URL.Path]; ok {
			_, _ = w.Write(body)
			return
		}
		http.NotFound(w, r)
	}))
	t.Cleanup(server.Close)
	app = t.TempDir()
	if err := os.WriteFile(filepath.Join(app, "right-stage.json"), []byte(config(server.URL)), 0o644); err != nil {
		t.Fatal(err)
	}
	return stager{system: "macos", cache: t.TempDir(), client: server.Client()}, app, asked
}

func read(t *testing.T, path string) string {
	t.Helper()
	text, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	return string(text)
}

func TestStagesDownloadsCopiesAndTheList(t *testing.T) {
	tool, library, font := tarball(t, "./tool", "the tool"), zipped(t, "lib/x.dylib", "the library"), []byte("the font")
	s, app, asked := setup(t, map[string][]byte{"/t": tool, "/l": library, "/f": font}, func(base string) string {
		return fmt.Sprintf(`{"clear":["run"],"files":[
			{"to":"run/tool","url":"%[1]s/t","sha256":"%[2]s","member":"tool","fileSha256":"%[3]s","executable":true},
			{"to":"run/x.dylib","url":"%[1]s/l","sha256":"%[4]s","member":"lib/x.dylib","fileSha256":"%[5]s"},
			{"to":"run/fonts/f.ttf","url":"%[1]s/f","sha256":"%[6]s"},
			{"to":"run/NOTICE.txt","from":"NOTICE.txt"},
			{"to":"run/other.dll","systems":["windows"],"url":"%[1]s/missing","sha256":"%[6]s"}],
			"lists":[{"to":"run/manifest.json","fields":{"schema":1}}]}`,
			base, sum(tool), sum([]byte("the tool")), sum(library), sum([]byte("the library")), sum(font))
	})
	for name, text := range map[string]string{"NOTICE.txt": "a notice", "run/left-over": "old"} {
		if err := os.MkdirAll(filepath.Dir(filepath.Join(app, name)), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(app, name), []byte(text), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	for range 2 {
		if err := s.run(filepath.Join(app, "right-stage.json")); err != nil {
			t.Fatal(err)
		}
	}
	if *asked != 3 {
		t.Errorf("asked the server %d times for 3 files; the second run must use the kept ones", *asked)
	}
	var list struct {
		Schema int
		Files  []struct {
			Path, SHA256 string
			Bytes        int
		}
	}
	if err := json.Unmarshal([]byte(read(t, filepath.Join(app, "run/manifest.json"))), &list); err != nil {
		t.Fatal(err)
	}
	want := map[string]string{"NOTICE.txt": "a notice", "fonts/f.ttf": "the font", "tool": "the tool", "x.dylib": "the library"}
	if list.Schema != 1 || len(list.Files) != len(want) {
		t.Fatalf("the list is %+v", list)
	}
	for _, f := range list.Files {
		if text := want[f.Path]; text == "" || f.SHA256 != sum([]byte(text)) || f.Bytes != len(text) || read(t, filepath.Join(app, "run", f.Path)) != text {
			t.Errorf("the list has %+v", f)
		}
	}
	if info, err := os.Stat(filepath.Join(app, "run/tool")); err != nil || runtime.GOOS != "windows" && info.Mode().Perm() != 0o755 {
		t.Errorf("the tool cannot be run: %v %v", info, err)
	}
}

func TestRefusesAFileThatIsNotThePinnedOne(t *testing.T) {
	good, wrong := tarball(t, "tool", "the tool"), sum([]byte("something else"))
	for name, pins := range map[string][2]string{"member": {sum(good), wrong}, "both": {wrong, wrong}} {
		t.Run(name, func(t *testing.T) {
			s, app, _ := setup(t, map[string][]byte{"/t": good}, func(base string) string {
				return fmt.Sprintf(`{"files":[{"to":"tool","url":"%s/t","sha256":"%s","member":"tool","fileSha256":"%s"}]}`, base, pins[0], pins[1])
			})
			err := s.run(filepath.Join(app, "right-stage.json"))
			if err == nil || !strings.Contains(err.Error(), "not the pinned") {
				t.Errorf("got %v", err)
			}
			if _, err := os.Stat(filepath.Join(app, "tool")); err == nil {
				t.Error("the wrong file was left in the app")
			}
		})
	}
}

// Fontshare packed the same font again on 28 December 2026, and every build that pinned the old zip stopped.
func TestAnArchiveThatWasPackedAgainIsTakenForTheFileInIt(t *testing.T) {
	old := sum([]byte("the zip as it was"))
	s, app, asked := setup(t, map[string][]byte{"/f": zipped(t, "font.woff2", "the font")}, func(base string) string {
		return fmt.Sprintf(`{"files":[{"to":"f","url":"%s/f","sha256":"%s","member":"font.woff2","fileSha256":"%s"}]}`, base, old, sum([]byte("the font")))
	})
	if err := s.run(filepath.Join(app, "right-stage.json")); err != nil || read(t, filepath.Join(app, "f")) != "the font" {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(s.cache, old)); err == nil || *asked != 2 {
		t.Errorf("the new zip was kept as the old one, or asked for %d times", *asked)
	}
}

func TestOnlyAPinnedDownloadIsOpenedAsAnInstallerOrPlacedWhole(t *testing.T) {
	wrong := sum([]byte("something else"))
	for because, file := range map[string]string{
		"so it is not opened": `"member":"x","fileSha256":"` + wrong + `"`,
		"not the pinned":      `"folder":"x"`,
	} {
		s, app, _ := setup(t, map[string][]byte{"/f": []byte("MZ an installer")}, func(base string) string {
			return fmt.Sprintf(`{"files":[{"to":"f","url":"%s/f","sha256":"%s",%s}]}`, base, wrong, file)
		})
		if err := s.run(filepath.Join(app, "right-stage.json")); err == nil || !strings.Contains(err.Error(), because) {
			t.Errorf("got %v, want %q", err, because)
		}
	}
}

func TestAKeptFileThatChangedIsFetchedAgain(t *testing.T) {
	font := []byte("the font")
	s, app, asked := setup(t, map[string][]byte{"/f": font}, func(base string) string {
		return fmt.Sprintf(`{"files":[{"to":"f","url":"%s/f","sha256":"%s"}]}`, base, sum(font))
	})
	if err := os.WriteFile(filepath.Join(s.cache, sum(font)), []byte("damaged"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := s.run(filepath.Join(app, "right-stage.json")); err != nil || *asked != 1 || read(t, filepath.Join(app, "f")) != "the font" {
		t.Errorf("got %v after %d downloads", err, *asked)
	}
}

func TestRefusesSettings(t *testing.T) {
	pin := strings.Repeat("a", 64)
	for name, text := range map[string]string{
		"clears its own folder":   `{"clear":["."]}`,
		"clears outside":          `{"clear":["../x"]}`,
		"writes outside":          `{"files":[{"to":"../x","from":"y"}]}`,
		"reads outside":           `{"files":[{"to":"x","from":"../y"}]}`,
		"no hash":                 `{"files":[{"to":"x","url":"https://example.com/x"}]}`,
		"plain http":              `{"files":[{"to":"x","url":"http://example.com/x","sha256":"` + pin + `"}]}`,
		"member without a hash":   `{"files":[{"to":"x","url":"https://example.com/x","sha256":"` + pin + `","member":"x"}]}`,
		"both from and url":       `{"files":[{"to":"x","from":"y","url":"https://example.com/x","sha256":"` + pin + `"}]}`,
		"unknown system":          `{"files":[{"to":"x","from":"y","systems":["mac"]}]}`,
		"unknown setting":         `{"file":[]}`,
		"a list that hides files": `{"lists":[{"to":"m.json","fields":{"files":[]}}]}`,
	} {
		t.Run(name, func(t *testing.T) {
			path := filepath.Join(t.TempDir(), "right-stage.json")
			if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
				t.Fatal(err)
			}
			if _, err := readConfig(path); err == nil {
				t.Error("was accepted")
			}
		})
	}
}

func TestStagesAFolderOfTheDownload(t *testing.T) {
	var packed bytes.Buffer
	z := zip.NewWriter(&packed)
	for _, name := range []string{"tool", "_internal/a.txt", "_internal/deep/b.txt"} {
		w, err := z.Create(name)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := w.Write([]byte(name)); err != nil {
			t.Fatal(err)
		}
	}
	if err := z.Close(); err != nil {
		t.Fatal(err)
	}
	settings := func(folder string) func(string) string {
		return func(base string) string {
			return fmt.Sprintf(`{"clear":["out"],"files":[{"to":"out/inner","url":"%s/tool.zip","sha256":"%s","folder":"%s"}]}`, base, sum(packed.Bytes()), folder)
		}
	}
	s, app, _ := setup(t, map[string][]byte{"/tool.zip": packed.Bytes()}, settings("_internal"))
	if err := s.run(filepath.Join(app, "right-stage.json")); err != nil {
		t.Fatal(err)
	}
	for place, want := range map[string]string{"out/inner/a.txt": "_internal/a.txt", "out/inner/deep/b.txt": "_internal/deep/b.txt"} {
		if got, err := os.ReadFile(filepath.Join(app, filepath.FromSlash(place))); err != nil || string(got) != want {
			t.Errorf("%s holds %q, %v", place, got, err)
		}
	}
	if _, err := os.Stat(filepath.Join(app, "out", "inner", "tool")); err == nil {
		t.Error("a file outside the folder was unpacked too")
	}
	s, app, _ = setup(t, map[string][]byte{"/tool.zip": packed.Bytes()}, settings("absent"))
	if err := s.run(filepath.Join(app, "right-stage.json")); err == nil {
		t.Error("a folder that is not in the download was accepted")
	}
}

// A program that is no installer names the problem; it is never run.
func TestRefusesAProgramThatIsNoInstaller(t *testing.T) {
	path := filepath.Join(t.TempDir(), "setup.exe")
	if err := os.WriteFile(path, []byte("MZ but nothing else"), 0o755); err != nil {
		t.Fatal(err)
	}
	err := members(path, func(string, io.Reader) error { return nil })
	if err == nil || !strings.Contains(err.Error(), "7-Zip") {
		t.Errorf("said %v", err)
	}
}

// A link in the app folder never carries a read or a write outside it.
func TestRefusesALinkOutOfTheAppFolder(t *testing.T) {
	for name, one := range map[string]struct {
		config, link string
		toFile       bool
	}{
		"source file":        {`{"files":[{"to":"out/a","from":"in"}]}`, "in", true},
		"source parent":      {`{"files":[{"to":"out/a","from":"in/kept"}]}`, "in", false},
		"destination parent": {`{"files":[{"to":"out/kept","from":"own"}]}`, "out", false},
		"destination":        {`{"files":[{"to":"out","from":"own"}]}`, "out", true},
		"cleared folder":     {`{"clear":["out/kept"]}`, "out", false},
		"listed folder":      {`{"lists":[{"to":"out/list.json"}]}`, "out", false},
	} {
		t.Run(name, func(t *testing.T) {
			outside := t.TempDir()
			kept := filepath.Join(outside, "kept")
			s, app, _ := setup(t, nil, func(string) string { return one.config })
			target := outside
			if one.toFile {
				target = kept
			}
			if err := errors.Join(os.WriteFile(kept, []byte("theirs"), 0o644), os.WriteFile(filepath.Join(app, "own"), []byte("ours"), 0o644)); err != nil {
				t.Fatal(err)
			}
			if err := os.Symlink(target, filepath.Join(app, one.link)); err != nil {
				t.Skip("this system makes no links:", err)
			}
			if err := s.run(filepath.Join(app, "right-stage.json")); err == nil {
				t.Error("was accepted")
			}
			if got := read(t, kept); got != "theirs" {
				t.Errorf("the file outside was changed: %q", got)
			}
			if entries, err := os.ReadDir(outside); err != nil || len(entries) != 1 {
				t.Errorf("the folder outside was changed: %v %v", entries, err)
			}
			if copied, err := os.ReadFile(filepath.Join(app, "out", "a")); err == nil && string(copied) == "theirs" {
				t.Error("the file outside was read")
			}
		})
	}
}
