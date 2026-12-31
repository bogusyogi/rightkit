package rightctl

import (
	"fmt"
	"os"
	"path/filepath"
	"testing"
)

// A folder with many entries has a size of its own on Windows, which a directory walk reports as 0.
func TestObserveTakesALargeFolderAsUnchanged(t *testing.T) {
	owner, scratch := t.TempDir(), t.TempDir()
	large := filepath.Join(owner, "large")
	if err := os.Mkdir(large, 0o700); err != nil {
		t.Fatal(err)
	}
	for n := range 300 {
		if err := os.WriteFile(filepath.Join(large, fmt.Sprintf("an entry with a long name %03d", n)), nil, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	isolation := &Isolation{OwnerRoots: []string{owner}, ScratchRoots: []string{scratch}}
	first, err := isolation.observe()
	if err != nil {
		t.Fatal(err)
	}
	if again, err := isolation.observe(); err != nil || again != first {
		t.Fatal("an untouched folder reads as changed", err)
	}
	if err := os.WriteFile(filepath.Join(large, "added"), nil, 0o600); err != nil {
		t.Fatal(err)
	}
	if after, err := isolation.observe(); err != nil || after == first {
		t.Fatal("an added file was not seen", err)
	}
}
