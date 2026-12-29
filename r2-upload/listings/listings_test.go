package listings

import (
	"encoding/json"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

const hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

// hub answers as GitHub does about a release that holds these files.
func hub(change func(map[string]any)) func(...string) ([]byte, error) {
	return func(args ...string) ([]byte, error) {
		if strings.Join(args, " ") != "api repos/example/app/releases/tags/v1.2.3" {
			return nil, errors.New("not found")
		}
		assets := []map[string]string{}
		for _, name := range []string{"Example_aarch64.dmg", "Example_x64-setup.exe", "example-1.2.3-macos-arm64.tar.xz", "example-1.2.3-linux-arm64.tar.xz", "example-1.2.3-linux-x86_64.tar.xz"} {
			assets = append(assets, map[string]string{"name": name, "digest": "sha256:" + hash})
		}
		answer := map[string]any{"tag_name": "v1.2.3", "draft": false, "prerelease": false, "assets": assets}
		if change != nil {
			change(answer)
		}
		return json.Marshal(answer)
	}
}

func settings(t *testing.T) *Config {
	t.Helper()
	c, err := ReadConfig("testdata/right-listings.json")
	if err != nil {
		t.Fatal(err)
	}
	return c
}

func TestWrite(t *testing.T) {
	out := filepath.Join(t.TempDir(), "made")
	if err := Write(settings(t), "1.2.3", out, hub(nil)); err != nil {
		t.Fatal(err)
	}
	want := map[string]bool{}
	walk := func(root string, seen func(name string, text []byte)) {
		err := filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
			if err != nil || entry.IsDir() {
				return err
			}
			text, err := os.ReadFile(path)
			name, _ := filepath.Rel(root, path)
			seen(filepath.ToSlash(name), []byte(strings.ReplaceAll(string(text), "\r\n", "\n")))
			return err
		})
		if err != nil {
			t.Fatal(err)
		}
	}
	made := map[string]string{}
	walk(out, func(name string, text []byte) { made[name] = string(text) })
	walk("testdata/made", func(name string, text []byte) {
		want[name] = true
		if made[name] != string(text) {
			t.Errorf("%s is\n%s\nnot\n%s", name, made[name], text)
		}
	})
	for name := range made {
		if !want[name] {
			t.Errorf("%s is not expected", name)
		}
	}
	if err := Write(settings(t), "1.2.3", out, hub(nil)); err == nil {
		t.Error("it wrote over an existing folder")
	}
}

func TestRefusesARelease(t *testing.T) {
	for name, change := range map[string]func(map[string]any){
		"draft":      func(m map[string]any) { m["draft"] = true },
		"prerelease": func(m map[string]any) { m["prerelease"] = true },
		"no file":    func(m map[string]any) { m["assets"] = m["assets"].([]map[string]string)[1:] },
		"no hash":    func(m map[string]any) { m["assets"].([]map[string]string)[0]["digest"] = "" },
	} {
		out := filepath.Join(t.TempDir(), "made")
		if err := Write(settings(t), "1.2.3", out, hub(change)); err == nil {
			t.Errorf("%s: accepted", name)
		}
		if _, err := os.Lstat(out); !errors.Is(err, fs.ErrNotExist) {
			t.Errorf("%s: left a folder", name)
		}
	}
	for _, version := range []string{"1.2", "v1.2.3", "1.2.3/../.."} {
		if err := Write(settings(t), version, filepath.Join(t.TempDir(), "made"), hub(nil)); err == nil {
			t.Errorf("version %q: accepted", version)
		}
	}
}

func TestRefusesASetting(t *testing.T) {
	text, err := os.ReadFile("testdata/right-listings.json")
	if err != nil {
		t.Fatal(err)
	}
	for _, change := range [][2]string{
		{`"Example Publisher"`, `"a\" do"`}, {`documents"`, `#{system(1)}"`}, {`"example-app"`, `"../x"`}, {`"bin/example"`, `"../example"`},
		{`"arm64",`, `"arm",`}, {`"linux-arm64"`, `"windows-arm64"`}, {`"ExamplePublisher.ExampleApp"`, `"Example"`}, {`"publisher"`, `"publishr"`},
	} {
		if !strings.Contains(string(text), change[0]) {
			t.Fatalf("the settings have no %s", change[0])
		}
		path := filepath.Join(t.TempDir(), "right-listings.json")
		if err := os.WriteFile(path, []byte(strings.Replace(string(text), change[0], change[1], 1)), 0o600); err != nil {
			t.Fatal(err)
		}
		if _, err := ReadConfig(path); err == nil {
			t.Errorf("%s: accepted", change[1])
		}
	}
}
