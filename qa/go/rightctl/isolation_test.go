package rightctl

import (
	"net"
	"os"
	"path/filepath"
	"testing"
)

func TestIsolationObservesLinksWithoutFollowingThem(t *testing.T) {
	owner, scratch, outside := t.TempDir(), t.TempDir(), t.TempDir()
	link := filepath.Join(owner, "link")
	if err := os.Symlink(outside, link); err != nil {
		t.Skipf("symlinks unavailable: %v", err)
	}
	p := Isolation{OwnerRoots: []string{owner}, ScratchRoots: []string{scratch}}
	before, err := p.observe()
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(outside, "state"), []byte("changed"), 0o600); err != nil {
		t.Fatal(err)
	}
	after, err := p.observe()
	if err != nil || before != after {
		t.Fatalf("outside data affected observation: %v", err)
	}
	if err := os.Remove(link); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(outside, "other"), link); err != nil {
		t.Fatal(err)
	}
	after, err = p.observe()
	if err != nil || before == after {
		t.Fatalf("changed link target was not observed: %v", err)
	}
	p.OwnerRoots = []string{link}
	if _, err := p.observe(); err == nil {
		t.Fatal("root alias accepted")
	}
}

func TestIsolationSocket(t *testing.T) {
	owner, scratch := t.TempDir(), t.TempDir()
	path := filepath.Join(owner, "socket")
	listener, err := net.Listen("unix", path)
	if err != nil {
		t.Skipf("Unix sockets unavailable: %v", err)
	}
	defer listener.Close()
	p := Isolation{OwnerRoots: []string{owner}, ScratchRoots: []string{scratch}}
	before, err := p.observe()
	if err != nil {
		t.Fatal(err)
	}
	if err := listener.Close(); err != nil {
		t.Fatal(err)
	}
	after, err := p.observe()
	if err != nil || before == after {
		t.Fatalf("removed socket was not observed: %v", err)
	}
}

func TestIsolationObservesAbsentAndChangingOwnerData(t *testing.T) {
	parent, scratch := t.TempDir(), t.TempDir()
	owner := filepath.Join(parent, "owner")
	p := Isolation{OwnerRoots: []string{owner}, ScratchRoots: []string{scratch}}
	absent, err := p.observe()
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(owner, 0o700); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(owner, "state")
	if err := os.WriteFile(path, []byte("first"), 0o600); err != nil {
		t.Fatal(err)
	}
	first, err := p.observe()
	if err != nil || first == absent {
		t.Fatalf("created owner data was not observed: %v", err)
	}
	stable, err := p.observe()
	if err != nil || stable != first {
		t.Fatalf("unchanged owner data was unstable: %v", err)
	}
	if err := os.WriteFile(path, []byte("other"), 0o600); err != nil {
		t.Fatal(err)
	}
	changed, err := p.observe()
	if err != nil || changed == first {
		t.Fatalf("changed owner data was not observed: %v", err)
	}
}
