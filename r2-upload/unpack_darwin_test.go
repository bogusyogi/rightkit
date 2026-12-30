package r2upload

import (
	"os"
	"os/exec"
	"path/filepath"
	"testing"
)

// macOS tags the files of an app, and 7-Zip can write each tag as a file of its own, which breaks the app's seal.
func TestATaggedAppKeepsItsSealWhenItsImageIsOpened(t *testing.T) {
	run := func(name string, args ...string) {
		t.Helper()
		if out, err := exec.Command(name, args...).CombinedOutput(); err != nil {
			t.Fatalf("%s %v: %v\n%s", name, args, err, out)
		}
	}
	image := filepath.Join(t.TempDir(), "Probe.dmg")
	source := t.TempDir()
	app := filepath.Join(source, "Probe.app")
	program := filepath.Join(app, "Contents", "MacOS", "Probe")
	if err := os.MkdirAll(filepath.Dir(program), 0o755); err != nil {
		t.Fatal(err)
	}
	plist := `<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>Probe</string>` +
		`<key>CFBundleIdentifier</key><string>com.orthiclabs.probe</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>`
	if err := os.WriteFile(filepath.Join(app, "Contents", "Info.plist"), []byte(plist), 0o644); err != nil {
		t.Fatal(err)
	}
	run("/bin/cp", "/usr/bin/true", program)
	run("/usr/bin/codesign", "--force", "--sign", "-", app)
	run("/usr/bin/xattr", "-w", "com.orthiclabs.tag", "tagged", filepath.Join(app, "Contents", "Info.plist"))
	run("/usr/bin/hdiutil", "create", "-quiet", "-fs", "HFS+", "-volname", "Probe", "-srcfolder", source, image)

	outer, inner := t.TempDir(), t.TempDir()
	if err := Unpack(image, "dmg", outer); err != nil {
		t.Fatal(err)
	}
	volumes, err := filepath.Glob(filepath.Join(outer, "*.hfs*"))
	if err != nil || len(volumes) != 1 {
		t.Fatalf("volumes %v: %v", volumes, err)
	}
	if err := Unpack(volumes[0], "hfs", inner); err != nil {
		t.Fatal(err)
	}
	opened := filepath.Join(inner, "Probe", "Probe.app")
	verify := func() error {
		return exec.Command("/usr/bin/codesign", "--verify", "--strict", "--all-architectures", filepath.Join(opened, "Contents", "MacOS", "Probe")).Run()
	}
	if err := verify(); err != nil {
		t.Fatalf("a sound app is refused: %v", err)
	}
	if err := os.WriteFile(filepath.Join(opened, "Contents", "Info.plist"), []byte(plist+" "), 0o644); err != nil {
		t.Fatal(err)
	}
	if verify() == nil {
		t.Fatal("an app with a changed Info.plist is accepted")
	}
	if err := os.WriteFile(filepath.Join(opened, "Contents", "Info.plist"), []byte(plist), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(opened, "Contents", "added"), []byte("added"), 0o644); err != nil {
		t.Fatal(err)
	}
	if verify() == nil {
		t.Fatal("an app with an added file is accepted")
	}
}
