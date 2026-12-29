package r2upload

import (
	"os"
	"path/filepath"
	"testing"
)

// A folder that only says it was signed gets no further: no token is read and nothing is asked of GitHub.
func TestAReleaseIsNotTakenAtItsWord(t *testing.T) {
	s := NewService()
	s.Token = func(name string) (string, error) { t.Errorf("read the %s token", name); return "", nil }
	s.GH = func(args ...string) ([]byte, error) { t.Errorf("ran gh %v", args); return nil, nil }
	for _, apply := range []bool{false, true} {
		_, err := s.Publish(plan(t, "1.0.0", Patch), apply)
		refused(t, err, "is not signed")
	}
}

// A file's name excuses it from nothing: whatever the manifest routes to customers is checked.
func TestAFileNamedLikeMetadataIsStillChecked(t *testing.T) {
	for _, name := range []string{"evil.sig", latestJSON} {
		body := []byte("nobody signed this")
		path := filepath.Join(t.TempDir(), name)
		if err := os.WriteFile(path, body, 0o600); err != nil {
			t.Fatal(err)
		}
		err := VerifySignedRelease(&Plan{Objects: []Object{{Key: "demo/installers/win/current/App.exe", SHA256: hash(body), file: path}}})
		refused(t, err, "a metadata name")
	}
}

// The metadata of a finished release, its .sig and a latest.json, is not among the files to check for signatures.
func TestMetadataBesideAReleaseIsNotTakenForAFile(t *testing.T) {
	folder := sealed(t, "1.0.0", program, nil)
	if err := os.WriteFile(filepath.Join(folder, latestJSON), []byte("{}"), 0o600); err != nil {
		t.Fatal(err)
	}
	p, err := NewPlan(folder, Patch, "", now)
	if err != nil {
		t.Fatal(err)
	}
	for _, object := range p.Objects {
		if name := filepath.Base(object.file); name == latestJSON || filepath.Ext(name) == ".sig" {
			t.Errorf("%s is among the files", name)
		}
	}
	refused(t, VerifySignedRelease(p), "is not signed") // the fixture's programs, not its metadata
}
