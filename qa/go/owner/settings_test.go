package owner

import (
	"os"
	"path/filepath"
	"testing"
)

func TestLoadSettingsReadsTheFirstFileAndRefusesABadLine(t *testing.T) {
	t.Setenv("RIGHTKIT_QA_SETTINGS", "")
	root := t.TempDir()
	if values, err := LoadSettings(root); err != nil || values != nil {
		t.Fatalf("no file: %v %v", values, err)
	}
	path := filepath.Join(root, "rightkit-qa.settings.env")
	if err := os.WriteFile(path, []byte("# note\r\nexport A=\"b c\"\r\nD='e'\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	values, err := LoadSettings(root)
	if err != nil || values["A"] != "b c" || values["D"] != "e" {
		t.Fatalf("parsed: %v %v", values, err)
	}
	if err := os.WriteFile(path, []byte("no equals\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := LoadSettings(root); err == nil {
		t.Fatal("a line with no = was read")
	}
	t.Setenv("RIGHTKIT_QA_SETTINGS", filepath.Join(root, "absent.env"))
	if _, err := LoadSettings(root); err == nil {
		t.Fatal("a named file that does not exist was skipped")
	}
}
