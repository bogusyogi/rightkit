package main

import (
	"bytes"
	"os"
	"path/filepath"
	"testing"
)

// None of these reach a device: each stops at the arguments or the config.
func TestExitCodes(t *testing.T) {
	config := filepath.Join(t.TempDir(), "config.json")
	if err := os.WriteFile(config, []byte(`{}`), 0o600); err != nil {
		t.Fatal(err)
	}
	for _, c := range []struct {
		code int
		args []string
	}{
		{0, []string{"--help"}},
		{2, nil},
		{2, []string{"--unknown"}},
		{2, []string{"--config", config}},
		{2, []string{"--config", config, "trace-summary"}},
		{2, []string{"--config", config, "shortcut-e2e"}},
		{2, []string{"--config", config, "shortcut-e2e", "--device", "d", "--output", "o", "--duration", "16"}},
		{2, []string{"--config", config, "shortcut-build"}},
		{1, []string{"--config", config + ".gone", "shortcut-build"}},
	} {
		var out, errs bytes.Buffer
		if code := run(c.args, &out, &errs); code != c.code {
			t.Errorf("%v: exit %d, want %d: %s", c.args, code, c.code, errs.String())
		}
	}
}
