package owner

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"unicode"
)

var settingsSearch = [3]string{
	".cache/qa/settings.env",
	".cache/e2e/settings.env",
	"rightkit-qa.settings.env",
}

func isRegularFile(path string) bool {
	info, err := os.Stat(path)
	return err == nil && info.Mode().IsRegular()
}

func settingsFile(root string) (string, error) {
	if named := os.Getenv("RIGHTKIT_QA_SETTINGS"); named != "" {
		if !isRegularFile(named) {
			return "", fmt.Errorf("RIGHTKIT_QA_SETTINGS names %s but no such file exists", named)
		}
		return named, nil
	}
	for _, rel := range settingsSearch {
		candidate := filepath.Join(root, filepath.FromSlash(rel))
		if isRegularFile(candidate) {
			return candidate, nil
		}
	}
	return "", nil
}

func unquoteSetting(v string) string {
	for _, q := range []string{"\"", "'"} {
		if len(v) >= 2 && strings.HasPrefix(v, q) && strings.HasSuffix(v, q) {
			return v[1 : len(v)-1]
		}
	}
	return v
}

// LoadSettings reads the first settings file for the app root; no file is not an error.
func LoadSettings(root string) (map[string]string, error) {
	path, err := settingsFile(root)
	if err != nil || path == "" {
		return nil, err
	}
	text, err := os.ReadFile(path)
	if err != nil {
		return nil, fmt.Errorf("settings %s: %w", path, err)
	}
	values := map[string]string{}
	for i, raw := range strings.Split(string(text), "\n") {
		raw = strings.TrimSuffix(raw, "\r")
		line := strings.TrimSpace(raw)
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		line = strings.TrimPrefix(line, "export ")
		k, v, ok := strings.Cut(line, "=")
		if !ok {
			return nil, fmt.Errorf("%s: settings line %d: expected KEY=VALUE, got '%s'", path, i+1, raw)
		}
		key := strings.TrimSpace(k)
		if key == "" || strings.ContainsFunc(key, unicode.IsSpace) {
			return nil, fmt.Errorf("%s: settings line %d: invalid key '%s'", path, i+1, k)
		}
		values[key] = unquoteSetting(strings.TrimSpace(v))
	}
	return values, nil
}

// TestTB is TB with the cleanup a harness registers.
type TestTB interface {
	TB
	Cleanup(func())
}

// TestHarness is the LiveHarness for a Go test: settings from the app root, a scratch folder kept
// when the test fails, the app binary's digest bound, and the real data restored at the end.
func TestHarness(t TestTB, config LiveAppConfig, scratchPrefix string) Harness {
	t.Helper()
	settings, err := LoadSettings(config.Root)
	if err != nil {
		t.Fatalf("rightkit-qa harness: %v", err)
	}
	scratch, err := os.MkdirTemp("", scratchPrefix)
	if err != nil {
		t.Fatalf("rightkit-qa harness: %v", err)
	}
	t.Cleanup(func() {
		if !t.Failed() {
			if err := os.RemoveAll(scratch); err != nil {
				t.Errorf("the scratch folder %s is still on disk: %v", scratch, err)
			}
		}
	})
	h := LiveHarness(config, scratch, settings)
	if tiers, ok := h.lookup("RIGHTKIT_QA_TIER"); ok {
		h.Tiers = tiers
	}
	binary := config.DefaultBinary
	if v, ok := h.lookup(config.BinarySetting); ok {
		binary = v
	}
	if isRegularFile(binary) {
		bound, err := h.WithIdentityFile(config.App, binary, nil)
		if err != nil {
			t.Fatalf("hash app binary: %v", err)
		}
		h = bound
	}
	t.Cleanup(func() {
		if _, err := h.Restore(); err != nil {
			t.Errorf("restore the owner's real data after the run (marker %s is kept for the next arm): %v", h.SnapshotMarkerPath(), err)
		}
	})
	return h
}

// Missing names the guards of a hidden installed launch that are not set.
func (g Guards) Missing() []string {
	var missing []string
	if g.RequireArmed == nil {
		missing = append(missing, "Guards.RequireArmed (snapshot::require_armed, the snapshot of the owner's real data)")
	}
	if g.RequireInstalled == nil {
		missing = append(missing, "Guards.RequireInstalled (require_installed, the installed-location rule)")
	}
	if g.RequirePass == nil {
		missing = append(missing, "Guards.RequirePass (require_pass, the owner pass for this machine, account and app)")
	}
	if g.StartFocusWatch == nil {
		missing = append(missing, "Guards.StartFocusWatch (FocusWatch, without which QuitReport.Focus is nil and focus.owned_never_frontmost cannot be proven)")
	}
	return missing
}

// LoadQa reads the app's QA config file under the app root.
func (c LiveAppConfig) LoadQa() (QaConfig, error) {
	return LoadQaConfig(filepath.Join(c.Root, c.QAConfig))
}
