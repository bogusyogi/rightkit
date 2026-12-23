package rightctl

import (
	"os"
	"path/filepath"
	"slices"
	"testing"
)

func TestFirstRunFolderNeedsAProgramThatKnowsIt(t *testing.T) {
	dir := t.TempDir()
	old, known := filepath.Join(dir, "old"), filepath.Join(dir, "known")
	for path, content := range map[string]string{old: "a program", known: "a " + firstRunMarker + " program"} {
		if err := os.WriteFile(path, []byte(content), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	if folder, err := firstRunFolder(old, dir); err == nil {
		t.Errorf("a program without a first run got %s", folder)
	}
	folder, err := firstRunFolder(known, dir)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(folder); !os.IsNotExist(err) {
		t.Errorf("the app's folder must not exist yet: %v", err)
	}
	if filepath.Dir(filepath.Dir(folder)) != dir {
		t.Errorf("not under the evidence folder: %s", folder)
	}
}

func TestFirstRunEnvironDecidesAlone(t *testing.T) {
	inherited := []string{"A=1", "rightkit_qa_first_run=x", "RIGHTKIT_QA_FIRST_RUN=y"}
	if got := firstRunEnviron(inherited, ""); !slices.Equal(got, []string{"A=1"}) {
		t.Errorf("no first run: %q", got)
	}
	if got := firstRunEnviron(inherited, "z"); !slices.Equal(got, []string{"A=1", "RIGHTKIT_QA_FIRST_RUN=z"}) {
		t.Errorf("first run: %q", got)
	}
}
