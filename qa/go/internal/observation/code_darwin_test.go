package observation

import (
	"os"
	"os/exec"
	"path/filepath"
	"testing"
)

func TestCodeDigestIgnoresOnlyTheSignature(t *testing.T) {
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	built, err := os.ReadFile(exe)
	if err != nil {
		t.Fatal(err)
	}
	want, err := CodeDigest(exe)
	if err != nil {
		t.Fatal(err)
	}
	copyOf := func(name string, data []byte) string {
		path := filepath.Join(t.TempDir(), name)
		if err := os.WriteFile(path, data, 0o700); err != nil {
			t.Fatal(err)
		}
		return path
	}
	sign := func(path, id string) {
		if out, err := exec.Command("/usr/bin/codesign", "--force", "--options", "runtime", "--identifier", id, "--sign", "-", path).CombinedOutput(); err != nil {
			t.Fatalf("codesign: %v\n%s", err, out)
		}
	}
	for _, id := range []string{"a", "a.much.longer.identifier.that.makes.the.signature.larger"} {
		signed := copyOf("signed", built)
		sign(signed, id)
		if whole, err := Digest(signed); err != nil || whole == mustDigest(t, exe) {
			t.Fatalf("the signature did not change the file: %v", err)
		}
		if got, err := CodeDigest(signed); err != nil || got != want {
			t.Fatalf("signed as %q: %s, %v; want %s", id, got, err, want)
		}
	}
	changed := append([]byte(nil), built...)
	changed[len(changed)/2] ^= 1
	swapped := copyOf("swapped", changed)
	sign(swapped, "a")
	if got, err := CodeDigest(swapped); err != nil || got == want {
		t.Fatalf("a changed program signed like the first passed: %v", err)
	}
	for name, data := range map[string][]byte{"text": []byte("#!/bin/sh\n"), "appended": append(append([]byte(nil), built...), 0), "cut": built[:len(built)-1], "header": built[:40]} {
		if got, err := CodeDigest(copyOf(name, data)); err == nil {
			t.Errorf("%s: accepted as %s", name, got)
		}
	}
}

func mustDigest(t *testing.T, path string) string {
	t.Helper()
	sum, err := Digest(path)
	if err != nil {
		t.Fatal(err)
	}
	return sum
}
