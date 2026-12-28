package r2upload

import (
	"archive/tar"
	"archive/zip"
	"bytes"
	"compress/gzip"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"unicode/utf16"
)

// qaCode is the text each kind of QA code leaves in a program that contains it. The marks come from
// rightkit-qa, rightkit-control and rightkit-tauri-shell; release_test.go fails when one of them changes there.
var qaCode = []struct {
	name string
	min  int
	text []string
}{
	{"the QA control server", 1, []string{"RIGHTKIT-QA-CONTROL-SERVER-PRESENT"}},
	{"the app's private dev entry point", 1, []string{"RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT"}},
	{"the shell's developer inspection", 1, []string{"RIGHTKIT-SHELL-DEV-INSPECT-COMPILED"}},
	{"a development owner key", 1, []string{linuxDevelopmentKey}},
	{"the WebDriver test driver", 2, []string{"tauri-plugin-wdio-webdriver", "tauri_plugin_wdio_webdriver", "wdio-webdriver:default"}},
}

// linuxDevelopmentKey opens the owner door of a Linux build in development. It is in rightkit-control's LINUX_DEVELOPMENT_KEYS, and no
// release may trust it.
const linuxDevelopmentKey = "\x04\xce\xf7\xc9\x94\x6a\xee\xe9\xdc\x80\x64\xe4\x3e\x6b\xfe\xab\x0e\xd4\xb2\xd1\x2b\x55\xee\x42\x9d\x6e\x75\x4a\x9d\x82\xd9\x91\x4e" +
	"\x6e\x97\x55\x7c\x70\xb6\x2f\x69\xdf\xcc\xa1\x3a\x49\x6a\x64\xf1\x78\xc5\xbc\x7c\x86\x69\xec\xc8\x3c\x6d\xe0\xbc\x33\xd3\x6c\x6b"

const maxNesting = 4

// CheckNoQACode opens every file of the plan and refuses QA code. A file it cannot open, or in which it finds no
// program at all, is refused too: a check that saw nothing has not passed.
func CheckNoQACode(plan *Plan) error {
	seen := map[string]bool{}
	for _, object := range plan.Objects {
		if seen[object.file] {
			continue
		}
		seen[object.file] = true
		programs, err := scanFile(object.file, 0)
		if err != nil {
			return fmt.Errorf("%s: %w", filepath.Base(object.file), err)
		}
		if programs == 0 {
			return fmt.Errorf("%s: found no program inside, so it cannot be checked for QA code", filepath.Base(object.file))
		}
	}
	return nil
}

// CheckFolderHasNoQACode is the same check on a built app that is not packed yet.
func CheckFolderHasNoQACode(folder string) error {
	programs, err := scanFolder(folder, 1)
	if err == nil && programs == 0 {
		err = errors.New("found no program inside, so it cannot be checked for QA code")
	}
	if err != nil {
		return fmt.Errorf("%s: %w", filepath.Base(folder), err)
	}
	return nil
}

// scanFile returns how many programs it read.
func scanFile(path string, depth int) (int, error) {
	if depth > maxNesting {
		return 0, errors.New("archives are nested too deeply to check for QA code")
	}
	file, err := os.Open(path)
	if err != nil {
		return 0, err
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return 0, err
	}
	head := make([]byte, 4)
	n, _ := io.ReadFull(file, head)
	head = head[:n]
	if _, err := file.Seek(0, io.SeekStart); err != nil {
		return 0, err
	}
	switch {
	case isDiskImage(file, info.Size()):
		// Compressed too. 7-Zip reads it on every system, so a Linux or Windows runner can check a Mac release.
		return inFolder(func(dir string) error { return Unpack(path, "dmg", dir) }, depth)
	case volumeKind(file) != "":
		return inFolder(func(dir string) error { return Unpack(path, volumeKind(file), dir) }, depth)
	case bytes.HasPrefix(head, []byte("PK\x03\x04")):
		return inFolder(func(dir string) error { return unzip(file, info.Size(), dir) }, depth)
	case bytes.HasPrefix(head, []byte{0x1f, 0x8b}):
		return inFolder(func(dir string) error { return gunzip(file, dir) }, depth)
	case !isProgram(head):
		return 0, nil
	}
	installer, err := scanProgram(file)
	if err == nil && !installer && depth == 0 {
		// What is released is an installer or an archive. A bare program here is one packed in a way this cannot open.
		err = errors.New("is a program, but not an installer that can be opened to check for QA code")
	}
	if err != nil || !installer {
		return 1, err
	}
	// The app inside an NSIS installer is compressed: the installer's own bytes say nothing about it.
	inside, err := inFolder(func(dir string) error { return Unpack(path, "nsis", dir) }, depth)
	if err == nil && inside == 0 {
		err = errors.New("found no program inside the installer, so it cannot be checked for QA code")
	}
	return inside + 1, err
}

func isProgram(head []byte) bool {
	for _, magic := range []string{"MZ", "\x7fELF", "\xfe\xed\xfa\xce", "\xfe\xed\xfa\xcf", "\xce\xfa\xed\xfe", "\xcf\xfa\xed\xfe", "\xca\xfe\xba\xbe", "\xca\xfe\xba\xbf"} {
		if bytes.HasPrefix(head, []byte(magic)) {
			return true
		}
	}
	return false
}

// scanProgram refuses QA code in one program, and says whether the program is an NSIS installer.
func scanProgram(r io.Reader) (installer bool, err error) {
	const overlap = 256
	found := map[string]bool{}
	chunk := make([]byte, 4<<20)
	var window []byte
	for {
		n, readErr := io.ReadFull(r, chunk)
		window = append(window, chunk[:n]...)
		installer = installer || bytes.Contains(window, []byte("NullsoftInst"))
		for _, kind := range qaCode {
			for _, text := range kind.text {
				found[text] = found[text] || bytes.Contains(window, []byte(text)) || bytes.Contains(window, utf16le(text))
			}
		}
		window = append([]byte(nil), window[max(0, len(window)-overlap):]...)
		if errors.Is(readErr, io.EOF) || errors.Is(readErr, io.ErrUnexpectedEOF) {
			break
		}
		if readErr != nil {
			return installer, readErr
		}
	}
	for _, kind := range qaCode {
		hits := 0
		for _, text := range kind.text {
			if found[text] {
				hits++
			}
		}
		if hits >= kind.min {
			return installer, fmt.Errorf("contains %s", kind.name)
		}
	}
	return installer, nil
}

func utf16le(text string) []byte {
	var out []byte
	for _, u := range utf16.Encode([]rune(text)) {
		out = append(out, byte(u), byte(u>>8))
	}
	return out
}

func scanFolder(root string, depth int) (int, error) {
	programs := 0
	err := filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if !entry.Type().IsRegular() {
			return nil
		}
		n, err := scanFile(path, depth)
		programs += n
		if err != nil {
			name, _ := filepath.Rel(root, path)
			return fmt.Errorf("%s: %w", name, err)
		}
		return nil
	})
	return programs, err
}

func inFolder(fill func(dir string) error, depth int) (int, error) {
	dir, err := os.MkdirTemp("", "right-upload-")
	if err != nil {
		return 0, err
	}
	defer os.RemoveAll(dir)
	if err := fill(dir); err != nil {
		return 0, fmt.Errorf("cannot be opened to check for QA code: %w", err)
	}
	return scanFolder(dir, depth+1)
}

func isDiskImage(file io.ReaderAt, size int64) bool {
	tail := make([]byte, 4)
	if size < 512 {
		return false
	}
	_, err := file.ReadAt(tail, size-512)
	return err == nil && string(tail) == "koly"
}

// volumeKind names the file system of a bare Mac volume: what 7-Zip gives for a disk image that has a partition table.
func volumeKind(file io.ReaderAt) string {
	at := func(offset int64, marks ...string) bool {
		mark := make([]byte, len(marks[0]))
		_, err := file.ReadAt(mark, offset)
		return err == nil && slices.Contains(marks, string(mark))
	}
	switch {
	case at(1024, "H+", "HX"):
		return "hfs"
	case at(32, "NXSB"):
		return "apfs"
	}
	return ""
}

func unzip(file io.ReaderAt, size int64, dir string) error {
	archive, err := zip.NewReader(file, size)
	if err != nil {
		return err
	}
	for i, entry := range archive.File {
		if !entry.Mode().IsRegular() {
			continue
		}
		body, err := entry.Open()
		if err != nil {
			return err
		}
		err = save(dir, i, entry.Name, body)
		body.Close()
		if err != nil {
			return err
		}
	}
	return nil
}

// gunzip unpacks a .tar.gz, or the one file of a plain .gz.
func gunzip(file io.Reader, dir string) error {
	plain, err := gzip.NewReader(file)
	if err != nil {
		return err
	}
	inner := filepath.Join(dir, "inner")
	out, err := os.Create(inner)
	if err != nil {
		return err
	}
	defer out.Close()
	if _, err := io.Copy(out, plain); err != nil {
		return err
	}
	if _, err := out.Seek(0, io.SeekStart); err != nil {
		return err
	}
	archive := tar.NewReader(out)
	for i := 0; ; i++ {
		header, err := archive.Next()
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			if i == 0 {
				return nil // not a tar: the one file inside is scanned as it is
			}
			return err
		}
		if header.Typeflag == tar.TypeReg {
			if err := save(dir, i, header.Name, archive); err != nil {
				return err
			}
		}
	}
	out.Close()
	return os.Remove(inner)
}

// save writes an archive entry under a name of our own, so no entry can write outside the folder.
func save(dir string, index int, name string, body io.Reader) error {
	base := filepath.Base(filepath.FromSlash(strings.ReplaceAll(name, `\`, "/")))
	out, err := os.OpenFile(filepath.Join(dir, fmt.Sprintf("%d-%s", index, strings.NewReplacer(":", "_", "/", "_").Replace(base))), os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	_, err = io.Copy(out, body)
	return errors.Join(err, out.Close())
}

// Unpack opens an installer or disk image with 7-Zip.
func Unpack(path, kind, dir string) error {
	for _, name := range []string{"7zz", "7z", "7za", `C:\Program Files\7-Zip\7z.exe`, `C:\Program Files (x86)\7-Zip\7z.exe`} {
		tool, err := exec.LookPath(name)
		if err != nil {
			continue
		}
		if out, err := exec.Command(tool, "x", "-t"+kind, "-y", "-o"+dir, "--", path).CombinedOutput(); err != nil {
			return fmt.Errorf("7-Zip: %s", strings.TrimSpace(string(out)))
		}
		return nil
	}
	return errors.New("7-Zip is needed to look inside an installer; install it")
}
