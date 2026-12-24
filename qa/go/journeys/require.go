package journeys

import (
	"os"
	"path/filepath"
	"testing"
)

// RequireFolders fails the test for every fault between root's journeys.toml and the journey folders under dir; see
// Manifest.FolderFaults for excused.
func RequireFolders(t testing.TB, root, dir string, excused map[string]string) {
	t.Helper()
	text, err := os.ReadFile(filepath.Join(root, "journeys.toml"))
	if err != nil {
		t.Fatal(err)
	}
	manifest, err := ReadManifest(root, string(text))
	if err != nil {
		t.Fatalf("journeys.toml: %v", err)
	}
	faults, err := manifest.FolderFaults(root, dir, excused)
	if err != nil {
		t.Fatal(err)
	}
	for _, fault := range faults {
		t.Error(fault)
	}
}
