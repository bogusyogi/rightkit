package r2upload

import (
	"archive/tar"
	"archive/zip"
	"bytes"
	"compress/gzip"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

const now = "2026-12-27T15:00:00.000Z"

var program = append([]byte("\xcf\xfa\xed\xfe"), make([]byte, 5000)...)

func zipOf(t *testing.T, name string, body []byte) []byte {
	t.Helper()
	var out bytes.Buffer
	w := zip.NewWriter(&out)
	f, err := w.Create(name)
	if err == nil {
		_, err = f.Write(body)
	}
	if err != nil || w.Close() != nil {
		t.Fatal(err)
	}
	return out.Bytes()
}

func tarGz(t *testing.T, name string, body []byte) []byte {
	t.Helper()
	var out bytes.Buffer
	z := gzip.NewWriter(&out)
	w := tar.NewWriter(z)
	if err := w.WriteHeader(&tar.Header{Name: name, Mode: 0o755, Size: int64(len(body)), Typeflag: tar.TypeReg}); err != nil {
		t.Fatal(err)
	}
	if _, err := w.Write(body); err != nil || w.Close() != nil || z.Close() != nil {
		t.Fatal(err)
	}
	return out.Bytes()
}

// sealed writes the folder packaging leaves behind; edit changes its manifest first.
func sealed(t *testing.T, version string, body []byte, edit func(map[string]any)) string {
	t.Helper()
	dir := t.TempDir()
	files := []any{}
	for _, f := range []struct {
		role, name string
		body       []byte
	}{
		{"installer", "App_" + version + ".zip", zipOf(t, "App.app/Contents/MacOS/app", body)},
		{"updater", "App.app.tar.gz", tarGz(t, "App.app/Contents/MacOS/app", body)},
		{"updater-signature", "App.app.tar.gz.sig", []byte("signature of " + version + "\n")},
	} {
		if err := os.WriteFile(filepath.Join(dir, f.name), f.body, 0o600); err != nil {
			t.Fatal(err)
		}
		files = append(files, map[string]any{"role": f.role, "name": f.name, "sha256": hash(f.body), "sizeBytes": len(f.body)})
	}
	updater := func(folder string) map[string]any {
		return map[string]any{"role": "updater", "name": "App.app.tar.gz", "signature": "App.app.tar.gz.sig", "platform": "darwin-aarch64", "key": "demo/" + folder + "/mac/current/App.app.tar.gz"}
	}
	m := map[string]any{"schema": 1, "app": "demo", "version": version, "platform": "mac", "rightReleaseVersion": "0.6.120",
		"checkpoints": []string{"signed", "sealed"}, "distribution": map[string]any{"provider": "r2-rightapps"}, "files": files,
		"routes": map[string]any{"update": []any{updater("updates")}, "patch": []any{updater("installers"),
			map[string]any{"role": "installer", "name": "App_" + version + ".zip", "key": "demo/installers/mac/current/App.zip", "versionedKey": "demo/installers/mac/versions/" + version + "/App_" + version + ".zip"}}}}
	if edit != nil {
		edit(m)
	}
	text, err := json.Marshal(m)
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "release-manifest.json"), text, 0o600); err != nil {
		t.Fatal(err)
	}
	return dir
}

func refused(t *testing.T, err error, want string) {
	t.Helper()
	if err == nil || !strings.Contains(err.Error(), want) {
		t.Fatalf("want an error with %q, got %v", want, err)
	}
}

func TestPlanRefusesWhatIsNotAFinishedR2Release(t *testing.T) {
	routes := func(m map[string]any, tier string) map[string]any {
		return m["routes"].(map[string]any)[tier].([]any)[0].(map[string]any)
	}
	for want, edit := range map[string]func(map[string]any){
		"not signed and sealed": func(m map[string]any) { m["checkpoints"] = []string{"sealed"} },
		"test package": func(m map[string]any) {
			m["rightkitRegistry"] = map[string]any{"snapshot": map[string]any{"inRepoSources": []string{"x"}}}
		},
		"it is r2-rightapps or github-releases": func(m map[string]any) { m["distribution"] = map[string]any{"provider": "elsewhere"} },
		"is not owner/name":                     func(m map[string]any) { m["distribution"] = map[string]any{"provider": "github-releases"} },
		"is not under demo/":                    func(m map[string]any) { routes(m, "patch")["key"] = "other/installers/mac/current/App.app.tar.gz" },
		"carries a version":                     func(m map[string]any) { routes(m, "patch")["key"] = "demo/installers/mac/current/App_1.2.3.app.tar.gz" },
		"updater platform":                      func(m map[string]any) { routes(m, "patch")["platform"] = "windows-x86_64" },
		"signature file":                        func(m map[string]any) { routes(m, "patch")["signature"] = "gone.sig" },
	} {
		_, err := NewPlan(sealed(t, "1.2.3", program, edit), Patch, "", now)
		refused(t, err, want)
	}
	dir := sealed(t, "1.2.3", program, nil)
	if err := os.WriteFile(filepath.Join(dir, "App.app.tar.gz"), []byte("other"), 0o600); err != nil {
		t.Fatal(err)
	}
	_, err := NewPlan(dir, Patch, "", now)
	refused(t, err, "is not the file that was packaged")
}

func TestQACodeNeverLeaves(t *testing.T) {
	check := func(body []byte) error {
		plan, err := NewPlan(sealed(t, "1.2.3", body, nil), Patch, "", now)
		if err != nil {
			t.Fatal(err)
		}
		return CheckNoQACode(plan)
	}
	if err := check(program); err != nil {
		t.Fatal(err)
	}
	for _, kind := range qaCode {
		marks := strings.Join(kind.text[:kind.min], "\x00")
		refused(t, check(append(program[:len(program):len(program)], marks...)), kind.name)
		// Split over the scanner's read boundary, and as Windows wide text.
		refused(t, check(append(append(program[:4:4], make([]byte, 4<<20-14)...), marks...)), kind.name)
		var wide []byte
		for _, text := range kind.text[:kind.min] {
			wide = append(wide, utf16le(text)...)
		}
		refused(t, check(append(program[:len(program):len(program)], wide...)), kind.name)
	}
	refused(t, check([]byte("no program at all")), "found no program inside")
}

func TestQAIsIndependentOfJourneyOutcome(t *testing.T) {
	dir := sealed(t, "1.2.3", program, nil)
	var digest string
	for _, outcome := range []string{"", "fail", "pass"} {
		if outcome != "" {
			if err := os.WriteFile(filepath.Join(dir, "journey-report.json"), []byte(`{"status":"`+outcome+`"}`), 0600); err != nil {
				t.Fatal(err)
			}
		}
		p, err := NewPlan(dir, Patch, "", now)
		if err != nil {
			t.Fatal(err)
		}
		if err = CheckNoQACode(p); err != nil {
			t.Errorf("journey %q affected clean package: %v", outcome, err)
		}
		data, err := os.ReadFile(filepath.Join(dir, "App_1.2.3.zip"))
		if err != nil {
			t.Fatal(err)
		}
		if digest != "" && digest != hash(data) {
			t.Fatal("artifact changed")
		}
		digest = hash(data)
	}
}

func TestPrivateOrUnreadablePartRefusesWholeRelease(t *testing.T) {
	refused(t, CheckNoQACode(&Plan{}), "no files")
	marked := append(program[:len(program):len(program)], "RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT"...)
	nested := zipOf(t, "App", marked)
	deep := program
	for i := 0; i <= maxNesting; i++ {
		deep = zipOf(t, "extra.zip", deep)
	}
	for _, tc := range []struct {
		name   string
		data   []byte
		reason string
	}{
		{"outer.zip", tarGz(t, "inside.zip", nested), "private dev entry point"},
		{"cut.zip", nested[:8], "cannot be opened"},
		{"broken.msix", []byte("incomplete archive"), "cannot be opened"},
		{"unreadable.zip", deep, "too deeply"},
		{"sample-dev.exe", program, "private dev entry point"},
		{"helper.zip", zipOf(t, "nested/Sample-DEV", program), "private dev entry point"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			dir := t.TempDir()
			for file, body := range map[string][]byte{"clean": program, tc.name: tc.data} {
				if err := os.WriteFile(filepath.Join(dir, file), body, 0600); err != nil {
					t.Fatal(err)
				}
			}
			refused(t, CheckFolderHasNoQACode(dir), tc.reason)
		})
	}
}

func TestAScriptNamedLikeAProgramIsReadAsText(t *testing.T) {
	script := "#!/bin/sh\nexec pulse chat hook\n"
	for _, tc := range []struct{ body, reason string }{
		{script, ""},
		{script + "# RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT\n", "private dev entry point"},
		{script + "\x00packed", "cannot be opened"},
		{script + "\xff\xfe", "cannot be opened"},
		{script + strings.Repeat("#\n", 40<<10), "cannot be opened"},
		{"echo no first line\n", "cannot be opened"},
	} {
		dir := t.TempDir()
		for file, body := range map[string][]byte{"clean": program, "hook.exe": []byte(tc.body)} {
			if err := os.WriteFile(filepath.Join(dir, file), body, 0o600); err != nil {
				t.Fatal(err)
			}
		}
		err := CheckFolderHasNoQACode(dir)
		if tc.reason != "" {
			refused(t, err, tc.reason)
		} else if err != nil {
			t.Fatal(err)
		}
	}
}

func TestQACodeIsFoundInsideRealInstallers(t *testing.T) {
	for _, name := range []string{"qa.dmg", "qa-apfs.dmg", "qa-plain.dmg", "qa-setup.exe"} {
		path := filepath.Join("testdata", name)
		raw, err := os.ReadFile(path)
		if err != nil {
			t.Fatal(err)
		}
		if bytes.Contains(raw, []byte(qaCode[0].text[0])) {
			t.Fatalf("%s must hide the text by compression, or this test proves nothing", name)
		}
		_, err = scanFile(path, 0)
		refused(t, err, "QA control server")
		clean := filepath.Join("testdata", strings.Replace(name, "qa", "clean", 1))
		if n, err := scanFile(clean, 0); err != nil || n == 0 {
			t.Fatalf("%s: %d programs, %v", clean, n, err)
		}
		cut := filepath.Join(t.TempDir(), name)
		if err := os.WriteFile(cut, append(raw[:len(raw)/2:len(raw)/2], raw[len(raw)-512:]...), 0o600); err != nil {
			t.Fatal(err)
		}
		if n, err := scanFile(cut, 0); err == nil && n > 0 {
			t.Fatalf("a damaged %s passed", name)
		}
	}
}

func TestAnInstallerOfAnUnknownKindIsRefused(t *testing.T) {
	path := filepath.Join(t.TempDir(), "setup.exe")
	if err := os.WriteFile(path, append([]byte("MZ"), make([]byte, 5000)...), 0o600); err != nil {
		t.Fatal(err)
	}
	_, err := scanFile(path, 0)
	refused(t, err, "not an installer that can be opened")
}

// The marks are written by RightKit's own QA code. One that is renamed there and not here would let QA code through.
func TestQAMarksAreTheOnesRightKitWrites(t *testing.T) {
	sources := map[string]string{
		"RIGHTKIT-QA-CONTROL-SERVER-PRESENT":  "../crates/rightkit-qa/src/embedded/mod.rs",
		"RIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT":  "../crates/rightkit-qa-host/src/service/session.rs",
		"RIGHTKIT-SHELL-DEV-INSPECT-COMPILED": "../crates/rightkit-tauri-shell/src/devtools.rs",
	}
	for _, kind := range qaCode {
		for _, mark := range kind.text {
			source, ours := sources[mark]
			if !ours {
				continue // the WebDriver plugin's own names
			}
			delete(sources, mark)
			text, err := os.ReadFile(source)
			if err != nil {
				t.Fatal(err)
			}
			if !bytes.Contains(text, []byte(`"`+mark+`"`)) {
				t.Errorf("%s no longer has %q", source, mark)
			}
		}
	}
	for mark := range sources {
		t.Errorf("qaCode does not look for %q", mark)
	}
}

// Old packages must still be refused after removal of the verifier.
func TestHistoricalLinuxDevelopmentKeyRemainsDenied(t *testing.T) {
	if hash([]byte(linuxDevelopmentKey)) != "cb768fb74f6ba6d42eb7eeabb12d68ae0fad83a69f925a09274ab612b180763a" {
		t.Fatal("the retired Linux development key changed")
	}
}

// The tool these replace started at 303 lines and reached 97,000. Each of these has one job and room for that job only.
func TestStaysSmall(t *testing.T) {
	for job, folders := range map[string][]string{"archive": {"internal/archive"}, "signed": {"internal/signed"}, "signinput": {"internal/signinput"}, "right-upload": {".", "cmd/right-upload"}, "right-package": {"pack", "cmd/right-package"}, "msix": {"msix"}, "notices": {"notices"},
		"signing": {"sign"}, "right-direct": {"direct", "cmd/right-direct"}, "right-listings": {"listings", "cmd/right-listings"}, "right-model": {"model", "cmd/right-model"}} {
		// right-upload has two destinations, R2 and GitHub Releases; right-package has a Mac half and a Windows half. Signing was part of
		// right-package, at 1800, until right-direct needed it too. The archive package also names the kinds that 7-Zip opens.
		// It keeps an app's folders, because the app's signature covers the files beside its program.
		// right-upload asks each file for its signature before a token is read: the checking is a job of its own, the call is not.
		// right-package checks each Windows PE or unsigned MSIX before signing: a job of its own.
		most := map[string]int{"archive": 121, "signed": 900, "signinput": 420, "right-upload": 1780, "right-package": 1600, "msix": 550, "notices": 420, "signing": 400, "right-direct": 1000, "right-listings": 400, "right-model": 130}[job]
		lines := 0
		for _, folder := range folders {
			files, _ := filepath.Glob(folder + "/*.go")
			for _, file := range files {
				if strings.HasSuffix(file, "_test.go") {
					continue
				}
				text, err := os.ReadFile(file)
				if err != nil {
					t.Fatal(err)
				}
				lines += bytes.Count(text, []byte("\n"))
			}
		}
		if lines == 0 || lines > most {
			t.Errorf("%s has %d lines; the most is %d: remove something, or put it in the Gate or the app", job, lines, most)
		}
	}
	mod, err := os.ReadFile("go.mod")
	if err != nil {
		t.Fatal(err)
	}
	for _, line := range strings.Split(string(mod), "\n") {
		if strings.HasPrefix(line, "require") && !strings.HasPrefix(line, "require golang.org/x/") {
			t.Errorf("%q: the only dependency is Go's own cryptography", line)
		}
	}
	// The fifth, right-model, uploads model archives: they are no app package, and wrangler stops at 300 MiB.
	if commands, _ := filepath.Glob("cmd/*"); len(commands) != 5 {
		t.Errorf("there are five commands, not %v", commands)
	}
}
