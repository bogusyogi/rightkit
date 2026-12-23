package main

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// None of these reach a device: each stops at the arguments or the config. The sections are empty
// objects, so a case whose check is gone stops at the section's fields with another message.
func TestExitCodes(t *testing.T) {
	config := filepath.Join(t.TempDir(), "config.json")
	if err := os.WriteFile(config, []byte(`{"shortcutE2e":{},"traceSummary":{}}`), 0o600); err != nil {
		t.Fatal(err)
	}
	for _, c := range []struct {
		code    int
		message string // how stderr starts
		args    []string
	}{
		{0, "", []string{"--help"}},
		{2, "--config is required", nil},
		{2, "Unknown option '--unknown'", []string{"--unknown"}},
		{2, "unknown command: (none)", []string{"--config", config}},
		{2, "trace-summary needs a trace file", []string{"--config", config, "trace-summary"}},
		{2, "--device and --output are required", []string{"--config", config, "shortcut-e2e"}},
		{2, "Capture duration must be", []string{"--config", config, "shortcut-e2e", "--device", "d", "--output", "o", "--duration", "16"}},
		{2, config + " has no shortcut section", []string{"--config", config, "shortcut-build"}},
		{1, "open ", []string{"--config", config + ".gone", "shortcut-build"}},
	} {
		var out, errs bytes.Buffer
		code := run(c.args, &out, &errs)
		if code != c.code || !strings.HasPrefix(errs.String(), c.message) || (c.message == "" && errs.Len() > 0) {
			t.Errorf("%v: exit %d, want %d and %q: %s", c.args, code, c.code, c.message, errs.String())
		}
	}
}
