package owner

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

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

// The config names a folder that is there, so an answer other than the refusal would mean it was looked at.
func TestEveryWayToTheOwnersDataIsRefused(t *testing.T) {
	dir, managed := t.TempDir(), filepath.Join(t.TempDir(), "managed")
	if err := os.WriteFile(filepath.Join(dir, "state"), []byte("private"), 0o600); err != nil {
		t.Fatal(err)
	}
	snapshot := SnapshotConfig{ExtraPaths: []string{dir}, ProcessNames: []string{"no-such-app"}}
	config := QaConfig{Snapshot: &snapshot}
	if got, err := config.RealDataDir(""); got != "" || !errors.Is(err, errOwnerData) {
		t.Errorf("the folder was given: %q, %v", got, err)
	}
	if text, present, err := config.ReadRealDataFile("", "state"); text != "" || present || !errors.Is(err, errOwnerData) {
		t.Errorf("the file was read: %v, %v", present, err)
	}
	if armed, err := ArmSnapshot("sample", snapshot, managed); armed != nil || !errors.Is(err, errOwnerData) {
		t.Errorf("the data was copied: %v", err)
	}
	if _, err := os.Stat(managed); !os.IsNotExist(err) {
		t.Errorf("a refused snapshot left its folder: %v", err)
	}
	live := defaultLiveArming()
	if live.required() == nil || live.declared(snapshot, nil) == nil {
		t.Error("the live harness still runs on the owner's data")
	}
}
