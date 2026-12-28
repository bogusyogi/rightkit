// Package pack turns a built app into a sealed release folder: signed, notarized, packed, and ready for right-upload.
//
// It builds nothing and uploads nothing. What it can read from the built app (version, name, processor types, the updater's
// public key) it reads there, so an app states only what the app itself cannot say.
package pack

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

// Config is an app's right-package.json. Its paths are relative to that file.
type Config struct {
	App        string   `json:"app"`
	Provider   string   `json:"provider"`   // r2-rightapps, or github-releases for a public app
	Repository string   `json:"repository"` // on GitHub, as owner/name; only for github-releases
	Mac        *Mac     `json:"mac"`
	Windows    *Windows `json:"windows"`
	folder     string
}

// Windows says where the Tauri project is that makes the installer, and what the download is called.
type Windows struct {
	Installer string `json:"installer"` // also the updater: Windows updates by running the new installer
	Project   string `json:"project"`   // the folder pnpm runs tauri in: tauri.conf.json is there or in its src-tauri
}

// Mac says how the Mac app is signed and what its downloads are called.
type Mac struct {
	// Installer and Updater are the names customers download, the same for every version. Without Updater the app has no updates.
	Installer string `json:"installer"`
	Updater   string `json:"updater"`
	// Background is the picture behind the icons in the disk image.
	Background string `json:"background"`
	// Entitlements and Identifiers are by path inside the app; "." is the app itself. A program that is not listed gets no
	// entitlements, and the name codesign gives it.
	Entitlements map[string]string `json:"entitlements"`
	Identifiers  map[string]string `json:"identifiers"`
	HashLists    []string          `json:"hashLists"` // by path inside the app: each lists the hashes of the files beside it
}

var downloadName = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]*$`)

// ReadConfig refuses a setting it does not know, so a misspelt one is never silently left out.
func ReadConfig(path string) (*Config, error) {
	text, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	decoder := json.NewDecoder(strings.NewReader(string(text)))
	decoder.DisallowUnknownFields()
	var c Config
	if err := decoder.Decode(&c); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	if err := decoder.Decode(new(any)); !errors.Is(err, io.EOF) {
		return nil, fmt.Errorf("%s: has text after the settings", path)
	}
	if c.folder, err = filepath.Abs(filepath.Dir(path)); err != nil {
		return nil, err
	}
	switch {
	case c.App == "":
		return nil, fmt.Errorf("%s: app is missing", path)
	case c.Provider != "r2-rightapps" && c.Provider != "github-releases":
		return nil, fmt.Errorf("%s: provider is %q; it is r2-rightapps or github-releases", path, c.Provider)
	case (c.Provider == "github-releases") != (c.Repository != ""):
		return nil, fmt.Errorf("%s: repository goes with the provider github-releases, and only with it", path)
	case c.Mac == nil && c.Windows == nil:
		return nil, fmt.Errorf("%s: has no mac or windows settings", path)
	}
	if c.Windows != nil {
		if !downloadName.MatchString(c.Windows.Installer) || !strings.HasSuffix(c.Windows.Installer, "-setup.exe") {
			return nil, fmt.Errorf("%s: windows.installer %q is not a -setup.exe file name", path, c.Windows.Installer)
		}
		c.Windows.Project = filepath.Join(c.folder, c.Windows.Project)
		err := mustBeFile(filepath.Join(c.Windows.Project, "src-tauri", "tauri.conf.json"))
		if err != nil && mustBeFile(filepath.Join(c.Windows.Project, "tauri.conf.json")) != nil {
			return nil, fmt.Errorf("%s: windows.project: %w", path, err)
		}
	}
	if c.Mac == nil {
		return &c, nil
	}
	switch {
	case !downloadName.MatchString(c.Mac.Installer) || !strings.HasSuffix(c.Mac.Installer, ".dmg"):
		return nil, fmt.Errorf("%s: mac.installer %q is not a .dmg file name", path, c.Mac.Installer)
	case (c.Mac.Updater != "" || c.Repository != "") && (!downloadName.MatchString(c.Mac.Updater) || !strings.HasSuffix(c.Mac.Updater, ".app.tar.gz")):
		return nil, fmt.Errorf("%s: mac.updater %q is not an .app.tar.gz file name", path, c.Mac.Updater)
	}
	if c.Mac.Background != "" {
		c.Mac.Background = filepath.Join(c.folder, c.Mac.Background)
		if err := mustBeFile(c.Mac.Background); err != nil {
			return nil, fmt.Errorf("%s: mac.background: %w", path, err)
		}
	}
	for program, plist := range c.Mac.Entitlements {
		c.Mac.Entitlements[program] = filepath.Join(c.folder, plist)
		if err := mustBeFile(c.Mac.Entitlements[program]); err != nil {
			return nil, fmt.Errorf("%s: mac.entitlements[%q]: %w", path, program, err)
		}
	}
	return &c, nil
}

// distribution is what the uploader needs to know: where the release goes and, on GitHub, which systems it waits for.
func (c *Config) distribution() map[string]any {
	systems := []string{}
	if c.Mac != nil {
		systems = append(systems, "darwin")
	}
	if c.Windows != nil {
		systems = append(systems, "windows")
	}
	return map[string]any{"provider": c.Provider, "repository": c.Repository, "systems": systems}
}

func mustBeFile(path string) error {
	info, err := os.Stat(path)
	if err == nil && !info.Mode().IsRegular() {
		err = fmt.Errorf("%s is not a file", path)
	}
	return err
}
