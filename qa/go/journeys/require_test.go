package journeys

import (
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

type folderRecorder struct {
	testing.TB
	faults []string
}

func (r *folderRecorder) Helper()           {}
func (r *folderRecorder) Error(args ...any) { r.faults = append(r.faults, fmt.Sprint(args...)) }
func (r *folderRecorder) Fatal(args ...any) {
	r.Error(args...)
	runtime.Goexit()
}
func (r *folderRecorder) Fatalf(format string, args ...any) { r.Fatal(fmt.Sprintf(format, args...)) }

func folderFaults(t *testing.T, manifest string, folders ...string) string {
	t.Helper()
	root := t.TempDir()
	for _, folder := range append([]string{"."}, folders...) {
		if err := os.MkdirAll(filepath.Join(root, "qa", "go", "journeys", folder), 0o700); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(filepath.Join(root, "journeys.toml"), []byte(manifest), 0o600); err != nil {
		t.Fatal(err)
	}
	r := &folderRecorder{}
	done := make(chan struct{})
	go func() {
		defer close(done)
		RequireFolders(r, root, "qa/go/journeys", nil)
	}()
	<-done
	return strings.Join(r.faults, "; ")
}

func TestEveryFolderAndEveryJourneyMustNameEachOther(t *testing.T) {
	if faults := folderFaults(t, head+entry("J-1", `state = "declared"`)); faults != "" {
		t.Errorf("a manifest without a fault: %q", faults)
	}
	faults := folderFaults(t, head+entry("J-1", ""), "stray")
	for _, want := range []string{"J-1 names no Go test under qa/go/journeys", "qa/go/journeys/stray is named by no journey"} {
		if !strings.Contains(faults, want) {
			t.Errorf("missing %q in %q", want, faults)
		}
	}
}
