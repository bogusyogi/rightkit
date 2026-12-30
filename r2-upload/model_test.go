package r2upload

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestAModelArchiveGoesUpOnceAndIsReadBack(t *testing.T) {
	w, s := newWorld(t)
	file := filepath.Join(t.TempDir(), "model.tar.gz")
	if err := os.WriteFile(file, []byte("weights"), 0o600); err != nil {
		t.Fatal(err)
	}
	sum := hash([]byte("weights"))
	key := "heardright/runtime-artifacts/objects/sha256/" + sum + "/model.tar.gz"
	upload := func(apply bool, want string) {
		t.Helper()
		got, err := s.UploadModel("heardright", file, sum, apply)
		if err != nil || got.Status != want || got.Key != key {
			t.Fatalf("want %s, got %+v, %v", want, got, err)
		}
	}
	upload(false, "would-upload")
	if len(w.writes) != 0 {
		t.Fatalf("a dry run wrote %v", w.writes)
	}
	upload(true, "uploaded")
	upload(true, "already-there")
	if len(w.writes) != 1 {
		t.Fatalf("the archive was written %d times", len(w.writes))
	}
	for where := range w.objects {
		w.objects[where] = []byte("damaged")
	}
	if _, err := s.UploadModel("heardright", file, sum, true); err == nil || !strings.Contains(err.Error(), "holds 7 bytes") {
		t.Fatalf("a damaged object passed: %v", err)
	}
	if len(w.writes) != 1 {
		t.Fatal("the stored object was replaced")
	}
}

func TestAModelArchiveThatIsNotThePinnedOneIsRefused(t *testing.T) {
	w, s := newWorld(t)
	file := filepath.Join(t.TempDir(), "model.tar.gz")
	if err := os.WriteFile(file, []byte("other"), 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := s.UploadModel("heardright", file, hash([]byte("weights")), true); err == nil {
		t.Fatal("the wrong archive was accepted")
	}
	if _, err := s.UploadModel("../x", file, hash([]byte("other")), true); err == nil {
		t.Fatal("a path was accepted as an app name")
	}
	if len(w.writes) != 0 {
		t.Fatalf("a refused archive was written: %v", w.writes)
	}
}
