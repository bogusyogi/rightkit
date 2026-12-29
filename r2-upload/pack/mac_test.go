//go:build darwin

package pack

import (
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
	"github.com/bogusyogi/rightkit/r2-upload/sign"
)

const entitlements = `<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>com.apple.security.network.client</key><true/></dict></plist>`

// sample builds a small real app: a main program, a helper app inside it, and a loose tool.
func sample(t *testing.T, text string) (job *Job, dir string) {
	t.Helper()
	dir = t.TempDir()
	private, public := testKey(t, 1, "")
	key, err := openUpdaterKey(private, "")
	if err != nil {
		t.Fatal(err)
	}
	source := write(t, filepath.Join(dir, "source", "main.go"), "package main\nfunc main() { println(`"+public+"`, `"+text+"`) }\n")
	tool := filepath.Join(dir, "source", "tool")
	if out, err := exec.Command("go", "build", "-o", tool, source).CombinedOutput(); err != nil {
		t.Fatalf("%v: %s", err, out)
	}
	program, err := os.ReadFile(tool)
	if err != nil {
		t.Fatal(err)
	}
	app := filepath.Join(dir, "Sample.app")
	info := func(name string) string {
		return `<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>` + name +
			`</string><key>CFBundleIdentifier</key><string>test.` + name + `</string><key>CFBundleShortVersionString</key><string>1.2.3</string></dict></plist>`
	}
	helper := "Contents/Library/LoginItems/Helper.app/"
	write(t, filepath.Join(app, "Contents/Info.plist"), info("sample"))
	write(t, filepath.Join(app, "Contents/MacOS/sample"), string(program))
	write(t, filepath.Join(app, "Contents/Resources/tool"), string(program))
	sum := fmt.Sprintf("%x", sha256.Sum256(program))
	write(t, filepath.Join(app, "Contents/Resources/manifest.json"), `{"schema":1,"files":[{"path":"tool","sha256":"`+sum+`","bytes":1}]}`)
	write(t, filepath.Join(app, helper+"Contents/Info.plist"), info("helper"))
	write(t, filepath.Join(app, helper+"Contents/MacOS/helper"), string(program))
	write(t, filepath.Join(dir, "helper.plist"), entitlements)
	write(t, filepath.Join(dir, "background.tiff"), "picture")
	config, err := ReadConfig(write(t, filepath.Join(dir, "right-package.json"), `{"app":"sample","provider":"r2-rightapps","mac":{
		"installer":"Sample_aarch64.dmg","updater":"Sample.app.tar.gz","background":"background.tiff",
		"entitlements":{"Contents/Library/LoginItems/Helper.app":"helper.plist"},"identifiers":{"Contents/Resources/tool":"test.tool"},"hashLists":["Contents/Resources/manifest.json"]}}`))
	if err != nil {
		t.Fatal(err)
	}
	return &Job{Config: config, App: app, Commit: "abc", Out: filepath.Join(dir, "out", "mac"), Log: func(string) {}, identity: "-", key: key}, dir
}

func namesIn(t *testing.T, dir string) (names []string) {
	t.Helper()
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	for _, entry := range entries {
		names = append(names, entry.Name())
	}
	return names
}

func treeOf(t *testing.T, root string) string {
	t.Helper()
	var all strings.Builder
	err := filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() {
			return err
		}
		content, err := os.ReadFile(path)
		all.WriteString(path + "\x00" + string(content))
		return err
	})
	if err != nil {
		t.Fatal(err)
	}
	return all.String()
}

// The whole of packaging on a real app and real macOS tools; only the certificate and Apple's notary are left out.
func TestPackagesARealApp(t *testing.T) {
	job, dir := sample(t, "")
	before := treeOf(t, job.App)
	if err := job.Package(); err != nil {
		t.Fatal(err)
	}
	if treeOf(t, job.App) != before {
		t.Error("the built app was changed")
	}
	host := "aarch64"
	if hosts, _ := hostsOf(filepath.Join(job.App, "Contents/MacOS/sample")); hosts[0] != host {
		host = "x64"
	}
	image := "Sample_1.2.3_" + host + ".dmg"
	if got := namesIn(t, job.Out); !slices.Equal(got, []string{"Sample.app.tar.gz", "Sample.app.tar.gz.sig", image, "release-manifest.json"}) {
		t.Errorf("the package holds %v", got)
	}
	if got := namesIn(t, filepath.Join(dir, "out")); len(got) != 1 {
		t.Errorf("packaging left files behind: %v", got)
	}

	// What a customer gets from the updater is signed inside and out, and the helper kept what it may do.
	if out, err := exec.Command("/usr/bin/tar", "-xzf", filepath.Join(job.Out, "Sample.app.tar.gz"), "-C", dir+"/source").CombinedOutput(); err != nil {
		t.Fatalf("%v: %s", err, out)
	}
	updated := filepath.Join(dir, "source", "Sample.app")
	if out, err := exec.Command("/usr/bin/codesign", "--verify", "--deep", "--strict", updated).CombinedOutput(); err != nil {
		t.Errorf("%v: %s", err, out)
	}
	has, err := sign.EntitlementsOf(filepath.Join(updated, "Contents/Library/LoginItems/Helper.app"))
	if err != nil || has["com.apple.security.network.client"] != true {
		t.Errorf("the helper's entitlements are %v: %v", has, err)
	}
	// Signing changed the tool, and the app looks it up in the list: the list says what the customer has.
	var list struct {
		Schema int
		Files  []struct {
			Sha256 string
			Bytes  int
		}
	}
	text, _ := os.ReadFile(filepath.Join(updated, "Contents/Resources/manifest.json"))
	tool, _ := os.ReadFile(filepath.Join(updated, "Contents/Resources/tool"))
	if err := json.Unmarshal(text, &list); err != nil || list.Schema != 1 || len(list.Files) != 1 ||
		list.Files[0].Sha256 != fmt.Sprintf("%x", sha256.Sum256(tool)) || list.Files[0].Bytes != len(tool) {
		t.Errorf("the hash list is %s: %v", text, err)
	}
	if job.Package() == nil {
		t.Error("a finished package was replaced")
	}
}

func TestRefusesBeforeAnyWork(t *testing.T) {
	for name, one := range map[string]struct {
		text   string
		change func(job *Job, dir string)
		want   string
	}{
		"QA code":       {"RIGHTKIT-QA-CONTROL-SERVER-PRESENT", func(*Job, string) {}, "QA control server"},
		"private entry": {"RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT", func(*Job, string) {}, "private dev entry point"},
		"entitlements for a program that is not there": {"", func(job *Job, dir string) {
			job.Config.Mac.Entitlements["Contents/MacOS/gone"] = filepath.Join(dir, "helper.plist")
		}, "Contents/MacOS/gone"},
		"a helper that would lose its entitlements": {"", func(job *Job, dir string) {
			helper := filepath.Join(job.App, "Contents/Library/LoginItems/Helper.app")
			if err := (sign.Signer{Identity: "-"}).Sign(helper, "--entitlements", filepath.Join(dir, "helper.plist")); err != nil {
				t.Fatal(err)
			}
			job.Config.Mac.Entitlements = nil
		}, "would lose them"},
		"a file that is not the one in its hash list": {"", func(job *Job, _ string) {
			list := filepath.Join(job.App, "Contents/Resources/manifest.json")
			if err := os.WriteFile(list, []byte(`{"files":[{"path":"tool","sha256":"00"}]}`), 0o644); err != nil {
				t.Fatal(err)
			}
		}, "is not the file"},
		"an app built with another updater key": {"", func(job *Job, _ string) {
			private, _ := testKey(t, 2, "")
			job.key, _ = openUpdaterKey(private, "")
		}, "refuse every update"},
		"a certificate this Mac does not have": {"", func(job *Job, _ string) { job.identity = "nobody at all" }, "cannot sign"},
	} {
		t.Run(name, func(t *testing.T) {
			job, dir := sample(t, one.text)
			one.change(job, dir)
			for _, start := range []func() error{job.Check, job.Package} {
				if err := start(); err == nil || !strings.Contains(err.Error(), one.want) {
					t.Errorf("got %v", err)
				}
			}
			if _, err := os.Stat(job.Out); err == nil {
				t.Error("a package was made")
			}
		})
	}
}

// An app that does not update itself has no updater key, so none may be asked for.
func TestPackagesAnAppWithoutUpdates(t *testing.T) {
	job, _ := sample(t, "")
	job.Config.Mac.Updater, job.key = "", nil
	t.Setenv("TAURI_SIGNING_PRIVATE_KEY", "not a key")
	if err := job.Package(); err != nil {
		t.Fatal(err)
	}
	if got := namesIn(t, job.Out); len(got) != 2 || filepath.Ext(got[0]) != ".dmg" || got[1] != "release-manifest.json" {
		t.Errorf("the package holds %v", got)
	}
}

func TestUnsignedImageSaysSoAndIsNeverUploaded(t *testing.T) {
	job, _ := sample(t, "")
	before := treeOf(t, job.App)
	if err := job.UnsignedImage(); err != nil {
		t.Fatal(err)
	}
	if treeOf(t, job.App) != before {
		t.Error("the built app was changed")
	}
	names := namesIn(t, job.Out)
	if len(names) != 2 || !strings.HasSuffix(names[0], "-unsigned.dmg") || names[1] != "release-manifest.json" {
		t.Fatalf("made %v", names)
	}
	if out, err := exec.Command("/usr/bin/hdiutil", "verify", filepath.Join(job.Out, names[0])).CombinedOutput(); err != nil {
		t.Fatalf("hdiutil verify: %s", out)
	}
	for _, tier := range []r2upload.Tier{r2upload.Patch, r2upload.Update} {
		if _, err := r2upload.NewPlan(job.Out, tier, "", ""); err == nil || !strings.Contains(err.Error(), "unsigned") {
			t.Errorf("%s: %v", tier, err)
		}
	}
}
