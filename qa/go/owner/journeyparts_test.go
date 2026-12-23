package owner

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestAControlWithoutANameIsReportedByRoleAndATruncatedTreeIsRefused(t *testing.T) {
	named := map[string]any{"role": "button", "name": "Save"}
	bare := map[string]any{"role": "textbox", "name": " "}
	text := map[string]any{"role": "paragraph", "name": ""}
	if err := controlsNamed("the form", []any{named, text}, false); err != nil {
		t.Fatal(err)
	}
	err := controlsNamed("the form", []any{named, bare, text}, false)
	want := "1 control(s) in the form have no accessible name; roles: textbox"
	if err == nil || err.Error() != want {
		t.Fatalf("got %v, want %s", err, want)
	}
	if controlsNamed("the form", []any{named}, true) == nil {
		t.Fatal("a truncated tree passed")
	}
}

func TestTheFocusWalkStopsAtTheControlAndAtItsLimit(t *testing.T) {
	presses := 0
	tab := func() error { presses++; return nil }
	reached, err := walkFocus(5, func() (bool, error) { return presses == 2, nil }, tab)
	if err != nil || !reached || presses != 2 {
		t.Fatalf("reached=%v presses=%d err=%v", reached, presses, err)
	}
	presses = 0
	reached, err = walkFocus(3, func() (bool, error) { return false, nil }, tab)
	if err != nil || reached || presses != 3 {
		t.Fatalf("reached=%v presses=%d err=%v", reached, presses, err)
	}
}

func TestTheInstalledAppIsNeverTakenForTheTesterBuild(t *testing.T) {
	dir := t.TempDir()
	installed, tester := filepath.Join(dir, "installed"), filepath.Join(dir, "tester")
	for _, path := range []string{installed, tester} {
		if err := os.WriteFile(path, []byte(path), 0o755); err != nil {
			t.Fatal(err)
		}
	}
	if err := refuseTheInstalled(tester, installed); err != nil {
		t.Fatal(err)
	}
	sep := string(filepath.Separator)
	same := refuseTheInstalled(dir+sep+"."+sep+"installed", installed)
	if same == nil || !strings.Contains(same.Error(), "the named binary is the installed app") {
		t.Fatalf("got %v", same)
	}
	link := filepath.Join(dir, "linked")
	if err := os.Link(installed, link); err != nil {
		t.Fatal(err)
	}
	if refuseTheInstalled(link, installed) == nil {
		t.Fatal("a hard link of the installed app passed")
	}
	if refuseTheInstalled(filepath.Join(dir, "absent"), installed) == nil ||
		refuseTheInstalled(tester, filepath.Join(dir, "absent")) == nil {
		t.Fatal("an absent file passed")
	}
}

func TestAnAbsentDataFileIsNotAnErrorAndTheSubfolderIsTakenOnlyWhenItExists(t *testing.T) {
	dir := t.TempDir()
	got, err := appDataDir(SnapshotConfig{ExtraPaths: []string{dir}}, snapAccountFolders)
	if err != nil || got != dir {
		t.Fatalf("got %q, %v", got, err)
	}
	if subdirOrSelf(dir, "data") != dir {
		t.Fatal("a missing subfolder was taken")
	}
	nested := filepath.Join(dir, "data")
	if err := os.Mkdir(nested, 0o700); err != nil {
		t.Fatal(err)
	}
	if subdirOrSelf(dir, "data") != nested {
		t.Fatal("the subfolder was not taken")
	}
	if _, present, err := readIfPresent(filepath.Join(nested, "absent")); present || err != nil {
		t.Fatalf("present=%v err=%v", present, err)
	}
	if _, _, err := readIfPresent(nested); err == nil {
		t.Fatal("an unreadable entry passed")
	}
}
