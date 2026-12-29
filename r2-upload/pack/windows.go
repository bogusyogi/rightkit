package pack

import (
	"bytes"
	"crypto/ed25519"
	"debug/pe"
	"embed"
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"strings"
	"time"
	"unicode/utf16"

	r2upload "github.com/bogusyogi/rightkit/r2-upload"
	"github.com/bogusyogi/rightkit/r2-upload/sign"
)

// On Windows, Tauri makes the installer from the built program. It has each part signed by the command it is given: the program,
// what is packed with it, the uninstaller and the installer. That command is this tool, as `right-package sign FILE`.

const (
	signedList = "RIGHT_PACKAGE_SIGNED" // the file in which each signing is noted
)

var installerName = regexp.MustCompile(`^(.+)_(\d+\.\d+\.\d+[^_]*)_(?:x64|arm64)-setup\.exe$`)

type readyWindows struct {
	version, triple, host string
	keys                  map[[8]byte]ed25519.PublicKey
	key                   *updaterKey
}

func (j *Job) checkWindows(scratch string) (*readyWindows, error) {
	if runtime.GOOS != "windows" {
		return nil, errors.New("a Windows app is packaged on Windows")
	}
	if j.Config.Windows == nil {
		return nil, errors.New("the settings have no windows part")
	}
	var r readyWindows
	var err error
	if r.version, r.host, err = aboutWindowsProgram(j.App); err != nil {
		return nil, err
	}
	r.triple = r.host + "-pc-windows-msvc"
	// The scan opens a folder; a program on its own is not something that is released.
	alone := filepath.Join(scratch, "alone")
	if err := copyFile(j.App, filepath.Join(alone, filepath.Base(j.App))); err != nil {
		return nil, err
	}
	if err := r2upload.CheckFolderHasNoQACode(alone); err != nil {
		return nil, err
	}
	if r.keys, r.key, err = j.updaterKeys(j.App); err != nil {
		return nil, err
	}
	own, err := os.Executable()
	if err != nil {
		return nil, err
	}
	trial := filepath.Join(scratch, "trial.exe")
	if err := copyFile(own, trial); err != nil {
		return nil, err
	}
	// This private trial is a copy of the scanner itself. It contains all
	// refusal strings and cannot be used as an application or signed part.
	if err := sign.WindowsFile(trial); err != nil {
		return nil, fmt.Errorf("this machine cannot sign: %w", err)
	}
	return &r, nil
}

// aboutWindowsProgram reads the version and processor of a program from the program.
func aboutWindowsProgram(path string) (version, host string, err error) {
	program, err := pe.Open(path)
	if err != nil {
		return "", "", fmt.Errorf("%s is not a Windows program: %w", filepath.Base(path), err)
	}
	machine := program.Machine
	program.Close()
	switch machine {
	case pe.IMAGE_FILE_MACHINE_AMD64:
		host = "x86_64"
	case pe.IMAGE_FILE_MACHINE_ARM64:
		host = "aarch64"
	default:
		return "", "", fmt.Errorf("%s is built for a processor this does not know: %#x", filepath.Base(path), machine)
	}
	content, err := os.ReadFile(path)
	if err != nil {
		return "", "", err
	}
	if version = productVersion(content); version == "" {
		return "", "", fmt.Errorf("%s does not say which version it is", filepath.Base(path))
	}
	return version, host, nil
}

var versionNumber = regexp.MustCompile(`^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$`)

// productVersion reads a program's version block: the name, padding, then the value, in two-byte letters. The name alone can also
// be somewhere in the code.
func productVersion(content []byte) string {
	for {
		_, after, found := bytes.Cut(content, wide("ProductVersion"))
		if !found {
			return ""
		}
		content = after
		for len(after) >= 2 && after[0] == 0 && after[1] == 0 {
			after = after[2:]
		}
		value := ""
		for ; len(after) >= 2 && after[0] != 0 && after[1] == 0; after = after[2:] {
			value += string(rune(after[0]))
		}
		if versionNumber.MatchString(value) {
			return value
		}
	}
}

func wide(text string) []byte {
	var out []byte
	for _, unit := range utf16.Encode([]rune(text)) {
		out = append(out, byte(unit), byte(unit>>8))
	}
	return out
}

func copyFile(from, to string) error {
	content, err := os.ReadFile(from)
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(to), 0o755); err != nil {
		return err
	}
	return os.WriteFile(to, content, 0o755)
}

func (j *Job) packWindows(scratch, sealed string) (*contents, error) {
	r, err := j.checkWindows(scratch)
	if err != nil {
		return nil, err
	}
	// Tauri takes the program from the build folder and signs it there, so it gets a build folder of its own.
	target := filepath.Join(scratch, "target")
	if err := copyFile(j.App, filepath.Join(target, r.triple, "release", filepath.Base(j.App))); err != nil {
		return nil, err
	}
	j.Log("making the installer for " + r.version)
	list := filepath.Join(scratch, "signed.txt")
	if err := j.runTauri(scratch, target, r.triple, list); err != nil {
		return nil, err
	}
	built, err := filepath.Glob(filepath.Join(target, r.triple, "release", "bundle", "nsis", "*-setup.exe"))
	if err != nil || len(built) != 1 {
		return nil, fmt.Errorf("Tauri made %d installers, not one: %v", len(built), built)
	}
	name := filepath.Base(built[0])
	if parts := installerName.FindStringSubmatch(name); parts == nil || parts[2] != r.version {
		return nil, fmt.Errorf("Tauri made %s from a program that is version %s: the project is not at the commit it was built from", name, r.version)
	}
	if err := checkSignedList(list); err != nil {
		return nil, err
	}
	// Customers run what is inside, so that is what is checked.
	inside := filepath.Join(scratch, "inside")
	if err := r2upload.Unpack(built[0], "nsis", inside); err != nil {
		return nil, err
	}
	found := 0
	err = filepath.WalkDir(inside, func(path string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() || !strings.EqualFold(entry.Name(), filepath.Base(j.App)) {
			return err
		}
		found++
		return sign.CheckWindowsFile(path)
	})
	if err != nil {
		return nil, err
	}
	if found == 0 {
		return nil, fmt.Errorf("the installer does not hold %s", filepath.Base(j.App))
	}
	if err := sign.CheckWindowsFile(built[0]); err != nil {
		return nil, err
	}
	if err := os.Rename(built[0], filepath.Join(sealed, name)); err != nil {
		return nil, err
	}
	if err := signAndCheckUpdater(filepath.Join(sealed, name), r.key, r.keys); err != nil {
		return nil, err
	}
	public, private := j.Config.App+"/installers/windows/current/", j.Config.App+"/updates/windows/current/"
	updater := func(place string) route {
		return route{"updater", name, name + ".sig", place + j.Config.Windows.Installer, "windows-" + r.host}
	}
	return &contents{
		version: r.version, platform: "win",
		files:  []sealedFile{{Role: "installer+updater", Name: name}, {Role: "updater-signature", Name: name + ".sig"}},
		patch:  []route{{Role: "installer", Name: name, Key: public + j.Config.Windows.Installer}, updater(public)},
		update: []route{updater(private)},
	}, nil
}

// templateFolder is the name an app's own installer hooks use to include the shared ones.
const templateFolder = "RIGHT_PACKAGE_TEMPLATES"

//go:embed templates
var installerTemplates embed.FS

// WriteTemplates puts the shared installer files in folder, for an app that makes its installer from its own NSIS script.
func WriteTemplates(folder string) error {
	files, err := fs.Sub(installerTemplates, "templates")
	if err != nil {
		return err
	}
	return os.CopyFS(folder, files)
}

func (j *Job) runTauri(scratch, target, triple, list string) error {
	own, err := os.Executable()
	if err != nil {
		return err
	}
	templates := filepath.Join(scratch, "installer")
	if err := WriteTemplates(templates); err != nil {
		return err
	}
	settings, err := json.Marshal(map[string]any{"bundle": map[string]any{
		"createUpdaterArtifacts": false,
		"windows": map[string]any{
			"signCommand": map[string]any{"cmd": own, "args": []string{"sign", "%1"}},
			"nsis":        map[string]any{"template": filepath.Join(templates, "nsis-in-place-upgrade.nsi")},
		},
	}})
	if err != nil {
		return err
	}
	file := filepath.Join(scratch, "tauri.json")
	if err := os.WriteFile(file, settings, 0o644); err != nil {
		return err
	}
	for name, value := range map[string]string{
		"CARGO_TARGET_DIR": target, signedList: list, templateFolder: templates,
		// The installer template has the uninstaller signed by the program and script named here, and stops when that fails.
		"RIGHT_RELEASE_SIGN_UNINSTALLER": "1", "RIGHT_RELEASE_NODE": own, "RIGHT_RELEASE_SIGN_WINDOWS": "sign",
	} {
		if err := os.Setenv(name, value); err != nil {
			return err
		}
	}
	_, err = sign.RunIn(j.Config.Windows.Project, 20*time.Minute, "pnpm", "exec", "tauri", "bundle", "--bundles", "nsis", "--target", triple, "--config", file)
	return err
}

// checkSignedList makes sure the installer and its uninstaller were both signed: an unsigned uninstaller has reached customers before.
func checkSignedList(list string) error {
	text, err := os.ReadFile(list)
	if err != nil {
		return fmt.Errorf("Tauri had nothing signed: %w", err)
	}
	if installers := strings.Count(string(text), "installer "); installers != 2 {
		return fmt.Errorf("an installer and its uninstaller are signed, but %d of the two were:\n%s", installers, text)
	}
	return nil
}

// SignWindowsFile signs one part of an installer for Tauri, and notes that it did.
func SignWindowsFile(path string) error {
	if err := r2upload.CheckWindowsSigningInput(path); err != nil {
		return err
	}
	if err := sign.WindowsFile(path); err != nil {
		return err
	}
	return noteSigned(path)
}

func noteSigned(path string) error {
	list := os.Getenv(signedList)
	if list == "" {
		return nil
	}
	content, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	kind := "program "
	if bytes.Contains(content, []byte("NullsoftInst")) {
		kind = "installer "
	}
	file, err := os.OpenFile(list, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)
	if err != nil {
		return err
	}
	_, err = file.WriteString(kind + path + "\n")
	return errors.Join(err, file.Close())
}
