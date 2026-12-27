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
	App      string `json:"app"`
	Provider string `json:"provider"` // r2-rightapps
	Mac      *Mac   `json:"mac"`
	folder   string
}

// Mac says how the Mac app is signed and what its downloads are called.
type Mac struct {
	// Installer and Updater are the names customers download. They stay the same from version to version.
	Installer string `json:"installer"`
	Updater   string `json:"updater"`
	// Background is the picture behind the icons in the disk image.
	Background string `json:"background"`
	// Entitlements and Identifiers are by path inside the app; "." is the app itself. A program that is not listed gets no
	// entitlements, and the name codesign gives it.
	Entitlements map[string]string `json:"entitlements"`
	Identifiers  map[string]string `json:"identifiers"`
}

var downloadName = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]*$`)

// ReadConfig refuses a setting it does not know, so a misspelt one is never silently left out.
func ReadConfig(path string) (*Config, error) {
	file, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	decoder := json.NewDecoder(file)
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
	case c.Provider != "r2-rightapps":
		return nil, fmt.Errorf("%s: provider is %q; only r2-rightapps is packaged here", path, c.Provider)
	case c.Mac == nil:
		return nil, fmt.Errorf("%s: has no mac settings", path)
	case !downloadName.MatchString(c.Mac.Installer) || !strings.HasSuffix(c.Mac.Installer, ".dmg"):
		return nil, fmt.Errorf("%s: mac.installer %q is not a .dmg file name", path, c.Mac.Installer)
	case !downloadName.MatchString(c.Mac.Updater) || !strings.HasSuffix(c.Mac.Updater, ".app.tar.gz"):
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

func mustBeFile(path string) error {
	info, err := os.Stat(path)
	if err == nil && !info.Mode().IsRegular() {
		err = fmt.Errorf("%s is not a file", path)
	}
	return err
}
