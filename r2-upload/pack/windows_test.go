package pack

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

func TestReadsTheVersionFromTheProgram(t *testing.T) {
	name, end := string(wide("ProductVersion")), "\x00\x00"
	program := "MZ" + name + string(wide(" is asked for here")) + end + name + end + end + string(wide("1.2.3-beta.1")) + end + "rest"
	if got := productVersion([]byte(program)); got != "1.2.3-beta.1" {
		t.Errorf("read %q", got)
	}
	if got := productVersion([]byte("MZ" + name)); got != "" {
		t.Errorf("read %q from a program without a version", got)
	}
}

// An installer whose uninstaller was not signed has reached customers.
func TestInstallerAndUninstallerAreBothSigned(t *testing.T) {
	dir := t.TempDir()
	list := filepath.Join(dir, "signed.txt")
	t.Setenv(signedList, list)
	if checkSignedList(list) == nil {
		t.Error("nothing was signed, and it was accepted")
	}
	program, installer := write(t, filepath.Join(dir, "app.exe"), "MZ"), write(t, filepath.Join(dir, "setup.exe"), "MZ NullsoftInst")
	for _, path := range []string{program, installer} {
		if err := noteSigned(path); err != nil {
			t.Fatal(err)
		}
	}
	if checkSignedList(list) == nil {
		t.Error("an unsigned uninstaller was accepted")
	}
	if err := noteSigned(installer); err != nil {
		t.Fatal(err)
	}
	if err := checkSignedList(list); err != nil {
		t.Error(err)
	}
}

// Tauri invokes the production signing command for each individual program, including helpers.
// A refusal must happen before contacting a signer. Invalid fixture bytes cannot be signed.
func TestSigningRejectsPrivatePart(t *testing.T) {
	dir := t.TempDir()
	list := filepath.Join(dir, "signed.txt")
	t.Setenv(signedList, list)
	t.Setenv("AZURE_SIGNTOOL_PATH", filepath.Join(dir, "unavailable.exe"))
	for _, file := range []string{"helper.dll", "helper.exe"} {
		path := write(t, filepath.Join(dir, file), "MZRIGHTKIT-PRIVATE-DEV-ENTRY-PRESENT")
		if err := SignWindowsFile(path); err == nil || !strings.Contains(err.Error(), "private dev entry point") {
			t.Errorf("signing %s: %v", file, err)
		}
	}
	spoofMSIX := write(t, filepath.Join(dir, "spoof.msix"), "MZ")
	if err := SignWindowsFile(spoofMSIX); err == nil || !strings.Contains(err.Error(), "not a valid MSIX") {
		t.Errorf("signing spoof.msix: %v", err)
	}
	if _, err := os.Stat(list); !os.IsNotExist(err) {
		t.Fatal("recorded a signature for a refused part")
	}
}

func TestWindowsSettings(t *testing.T) {
	dir := t.TempDir()
	write(t, filepath.Join(dir, "app", "src-tauri", "tauri.conf.json"), "{}")
	write(t, filepath.Join(dir, "flat", "tauri.conf.json"), "{}")
	write(t, filepath.Join(dir, "neither", "package.json"), "{}")
	read := func(windows string) error {
		_, err := ReadConfig(write(t, filepath.Join(dir, "right-package.json"), `{"app":"sample","provider":"r2-rightapps","windows":`+windows+`}`))
		return err
	}
	for _, project := range []string{"app", "flat"} {
		if err := read(`{"installer":"Sample_x64-setup.exe","project":"` + project + `"}`); err != nil {
			t.Error(err)
		}
	}
	for _, bad := range []string{`{"installer":"Sample.exe","project":"app"}`, `{"installer":"Sample_x64-setup.exe","project":"gone"}`, `{"installer":"Sample_x64-setup.exe","project":"neither"}`, `null`} {
		if read(bad) == nil {
			t.Errorf("%s was accepted", bad)
		}
	}
	if _, err := os.Stat(filepath.Join(dir, "app")); err != nil {
		t.Error(err)
	}
}

// Every file the installer includes from its own folder must be there, or an app only finds out while it is being packaged.
func TestTheInstallerTemplatesAreComplete(t *testing.T) {
	folder := filepath.Join(t.TempDir(), "installer")
	if err := WriteTemplates(folder); err != nil {
		t.Fatal(err)
	}
	files, err := os.ReadDir(folder)
	if err != nil {
		t.Fatal(err)
	}
	needed := regexp.MustCompile(`(?:__FILEDIR__|RK_TEMPLATES)\}\\([A-Za-z0-9.-]+)`)
	found := 0
	for _, file := range files {
		text, err := os.ReadFile(filepath.Join(folder, file.Name()))
		if err != nil {
			t.Fatal(err)
		}
		for _, include := range needed.FindAllStringSubmatch(string(text), -1) {
			found++
			if _, err := os.Stat(filepath.Join(folder, include[1])); err != nil {
				t.Errorf("%s includes %s, which is not there", file.Name(), include[1])
			}
		}
	}
	if found == 0 {
		t.Error("no include was found")
	}
	main, err := os.ReadFile(filepath.Join(folder, "nsis-in-place-upgrade.nsi"))
	if err != nil || !strings.Contains(string(main), "!uninstfinalize") {
		t.Error("the main template does not sign the uninstaller:", err)
	}
	// makensis refuses a plugin folder that comes after a plugin was used, and the first include uses one.
	first, last := strings.Index(string(main), "\n!include "), strings.LastIndex(string(main), "!addplugindir ")
	if last < 0 || first < last {
		t.Errorf("a plugin folder is added at %d, after the first include at %d", last, first)
	}
}

// The bundler gets no release key or token, runs none of the app's shell commands, and in CI is never the app's own.
func TestTheBundlerIsKeptApartFromTheApp(t *testing.T) {
	got := bundlerEnv([]string{"PATH=p", "AZURE_CLIENT_ID=a", "TAURI_SIGNING_PRIVATE_KEY=k", "Tauri_Signing_Private_Key_Password=k", "CLOUDFLARE_API_TOKEN=c",
		"RIGHTAPPS_RELEASE_TOKEN=r", "GH_TOKEN=g", "GITHUB_TOKEN=g", "APPLE_API_KEY=x"})
	if strings.Join(got, " ") != "PATH=p AZURE_CLIENT_ID=a" {
		t.Errorf("the bundler gets %q", got)
	}
	settings, err := tauriSettings("own", "templates")
	if err != nil || !strings.Contains(string(settings), `"build":{"beforeBuildCommand":"","beforeBundleCommand":""}`) {
		t.Errorf("%s, %v", settings, err)
	}
	project := t.TempDir()
	t.Setenv("GITHUB_ACTIONS", "true")
	for _, bad := range []string{"", write(t, filepath.Join(project, "node_modules", "tauri.exe"), "MZ"), t.TempDir()} {
		t.Setenv(tauriBin, bad)
		if name, _, err := tauriCommand(project); err == nil {
			t.Errorf("%q: would run %s", bad, name)
		}
	}
	t.Setenv(tauriBin, write(t, filepath.Join(t.TempDir(), "cargo-tauri.exe"), "MZ"))
	if name, args, err := tauriCommand(project); err != nil || len(args) != 0 || filepath.Base(name) != "cargo-tauri.exe" {
		t.Errorf("%s %v: %v", name, args, err)
	}
}
