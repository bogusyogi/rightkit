package r2upload

import (
	"bytes"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func TestQACodeWithoutAMarkIsFoundByItsSource(t *testing.T) {
	scan := func(text string, before int) error {
		body := append(append(append([]byte(nil), program...), make([]byte, before)...), text...)
		_, err := scanProgram(bytes.NewReader(body))
		return err
	}
	for _, text := range []string{
		`C:\u\registry\src\index.crates.io-1949cf8c6b5b557f\rightkit-control-0.7.0\src\lib.rs`,
		"/registry/src/index.crates.io-1949cf8c6b5b557f/rightkit-qa-host-0.4.1/src/service/mod.rs",
		"/registry/src/x/rightkit-qa-0.11.2/src/embedded/mod.rs",
		"/registry/src/x/rightkit-qa-core-0.12.1-rc.1/src/lib.rs",
		"crates/rightkit-qa-desktop/src/lib.rs",
		`crates\\rightkit-qa\\src\\lib.rs`,
		"github.com/bogusyogi/rightkit/qa/go/rightctl.(*Session).Close",
	} {
		// The second place is split over the scanner's read boundary.
		for _, before := range []int{0, 4<<20 - len(program) - 20} {
			refused(t, scan(text, before), "compiled from a RightKit QA package")
		}
	}
	for _, text := range []string{
		"rightkit-qa-chrome", "@rightkit/qa-chrome/src/index.ts", "rightkit-qa-bin", "rightkit-agent-tools-0.5.2/src/lib.rs",
		"rightkit-control-plane", "rightkit-quality-1.0.0/src/lib.rs", "bogusyogi/rightkit/qa-notes",
	} {
		if err := scan(text, 0); err != nil {
			t.Errorf("%q in a clean app is refused: %v", text, err)
		}
	}
}

// A QA crate with a new kind of name would pass the scan. Each one is listed here, or renamed.
func TestEveryQACrateIsKnownByItsSource(t *testing.T) {
	folders, err := filepath.Glob("../crates/rightkit-*")
	if err != nil || len(folders) == 0 {
		t.Fatalf("no crates to compare with: %v", err)
	}
	for _, folder := range folders {
		name := filepath.Base(folder)
		manifest, err := os.ReadFile(filepath.Join(folder, "Cargo.toml"))
		if err != nil {
			continue
		}
		qa := name == "rightkit-control" || strings.HasPrefix(name, "rightkit-qa") || bytes.Contains(manifest, []byte("QA-only"))
		if got := qaSource.MatchString(name + "-1.2.3/src/lib.rs"); got != qa {
			t.Errorf("%s: refused %v, QA crate %v", name, got, qa)
		}
	}
}

func TestQACodeIsFoundInEveryKindOfArchive(t *testing.T) {
	tool := ""
	for _, name := range []string{"7zz", "7z", "7za", `C:\Program Files\7-Zip\7z.exe`} {
		if path, err := exec.LookPath(name); err == nil {
			tool = path
			break
		}
	}
	if tool == "" {
		t.Fatal("7-Zip is needed, as it is to release")
	}
	for _, kind := range []string{"7z", "tar", "xz", "bzip2"} {
		for name, text := range map[string]string{"clean": "", "qa": "/x/rightkit-control-0.7.0/src/lib.rs"} {
			dir := t.TempDir()
			if err := os.WriteFile(filepath.Join(dir, "helper.exe"), append(append([]byte(nil), program...), text...), 0o600); err != nil {
				t.Fatal(err)
			}
			packed := filepath.Join(dir, "resources.dat")
			cmd := exec.Command(tool, "a", "-t"+kind, packed, "helper.exe")
			cmd.Dir = dir
			if out, err := cmd.CombinedOutput(); err != nil {
				t.Fatalf("%s: %v %s", kind, err, out)
			}
			made, err := filepath.Glob(packed + "*")
			if err != nil || len(made) != 1 {
				t.Fatalf("%s made %v", kind, made)
			}
			n, err := scanFile(made[0], 1)
			if name == "qa" {
				refused(t, err, "compiled from a RightKit QA package")
			} else if err != nil || n != 1 {
				t.Errorf("%s: %d programs, %v", kind, n, err)
			}
		}
	}
}

// 7-Zip makes none of these, so the systems' own tools do.
func TestQACodeIsFoundInArchivesOfTheSystem(t *testing.T) {
	makers := map[string][]string{"windows": {"makecab helper.exe resources.dat"},
		"darwin": {"xar -cf resources.dat helper.exe", "echo helper.exe | cpio -o -H newc > resources.dat", "echo helper.exe | cpio -o -H odc > resources.dat"}}[runtime.GOOS]
	for _, maker := range makers {
		for name, text := range map[string]string{"clean": "", "qa": "/x/rightkit-control-0.7.0/src/lib.rs"} {
			dir := t.TempDir()
			if err := os.WriteFile(filepath.Join(dir, "helper.exe"), append(append([]byte(nil), program...), text...), 0o600); err != nil {
				t.Fatal(err)
			}
			cmd := exec.Command("sh", "-c", maker)
			if runtime.GOOS == "windows" {
				cmd = exec.Command("cmd", "/c", maker)
			}
			cmd.Dir = dir
			if out, err := cmd.CombinedOutput(); err != nil {
				t.Fatalf("%s: %v %s", maker, err, out)
			}
			n, err := scanFile(filepath.Join(dir, "resources.dat"), 1)
			if name == "qa" {
				refused(t, err, "compiled from a RightKit QA package")
			} else if err != nil || n != 1 {
				t.Errorf("%s: %d programs, %v", maker, n, err)
			}
		}
	}
}

func TestAnArchiveThatCannotBeOpenedIsRefused(t *testing.T) {
	for name, magic := range map[string]string{"pbzx": "pbzx", "rar": "Rar!\x1a\x07\x00", "rar5": "Rar!\x1a\x07\x01\x00", "rpm": "\xed\xab\xee\xdb",
		"msi": "\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1", "zstd": "\x28\xb5\x2f\xfd", "cab": "MSCF\x00\x00\x00\x00"} {
		file := filepath.Join(t.TempDir(), "resources.dat")
		if err := os.WriteFile(file, []byte(magic+strings.Repeat("damaged ", 100)), 0o600); err != nil {
			t.Fatal(err)
		}
		if n, err := scanFile(file, 1); err == nil {
			t.Errorf("%s: a damaged archive passed with %d programs", name, n)
		}
	}
}
