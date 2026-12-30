package archive

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"io/fs"
	"os"
	"path/filepath"
	"testing"
)

type entry struct{ name, link, body string }

func packed(t *testing.T, entries []entry) *bytes.Buffer {
	t.Helper()
	var out bytes.Buffer
	zipped := gzip.NewWriter(&out)
	files := tar.NewWriter(zipped)
	for _, one := range entries {
		header := &tar.Header{Name: one.name, Mode: 0o755, Size: int64(len(one.body)), Typeflag: tar.TypeReg}
		if one.link != "" {
			header.Typeflag, header.Linkname = tar.TypeSymlink, one.link
		}
		if err := files.WriteHeader(header); err != nil {
			t.Fatal(err)
		}
		if _, err := files.Write([]byte(one.body)); err != nil {
			t.Fatal(err)
		}
	}
	if err := files.Close(); err != nil {
		t.Fatal(err)
	}
	if err := zipped.Close(); err != nil {
		t.Fatal(err)
	}
	return &out
}

func TestAnAppInATarKeepsItsFolders(t *testing.T) {
	dir := t.TempDir()
	if err := Gzip(packed(t, []entry{{name: "A.app/Contents/MacOS/A", body: "program"}, {name: "A.app/Contents/Info.plist", body: "plist"}}), dir); err != nil {
		t.Fatal(err)
	}
	for name, want := range map[string]string{"MacOS/A": "program", "Info.plist": "plist"} {
		got, err := os.ReadFile(filepath.Join(dir, "folders", "A.app", "Contents", filepath.FromSlash(name)))
		if err != nil || string(got) != want {
			t.Errorf("%s: %q, %v", name, got, err)
		}
	}
}

func TestNoEntryOfATarIsLostOrLeavesTheFolder(t *testing.T) {
	parent := t.TempDir()
	dir, outside := filepath.Join(parent, "in"), filepath.Join(parent, "outside")
	for _, one := range []string{dir, outside} {
		if err := os.Mkdir(one, 0o700); err != nil {
			t.Fatal(err)
		}
	}
	bodies := map[string]bool{"above": true, "absolute": true, "through a link": true, "first": true, "second": true}
	if err := Gzip(packed(t, []entry{
		{name: "../../outside/a", body: "above"},
		{name: filepath.ToSlash(filepath.Join(outside, "b")), body: "absolute"},
		{name: "door", link: outside},
		{name: "door/c", body: "through a link"},
		{name: "same", body: "first"},
		{name: "same", body: "second"},
	}), dir); err != nil {
		t.Fatal(err)
	}
	if left, err := os.ReadDir(outside); err != nil || len(left) != 0 {
		t.Fatalf("written outside the folder: %v, %v", left, err)
	}
	if err := filepath.WalkDir(dir, func(at string, one fs.DirEntry, err error) error {
		if err != nil || !one.Type().IsRegular() {
			return err
		}
		body, err := os.ReadFile(at)
		delete(bodies, string(body))
		return err
	}); err != nil {
		t.Fatal(err)
	}
	if len(bodies) != 0 {
		t.Fatalf("not there to be checked: %v", bodies)
	}
}
