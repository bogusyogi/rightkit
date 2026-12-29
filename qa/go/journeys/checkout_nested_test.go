package journeys

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/gateoutput"
	"github.com/bogusyogi/rightkit/qa/go/proc"
)

func TestNestedFixtureChecksWholeRepository(t *testing.T) {
	root := t.TempDir()
	dir := filepath.Join(root, "fixture")
	if err := os.Mkdir(dir, 0o700); err != nil {
		t.Fatal(err)
	}
	write := func(file, data string) {
		t.Helper()
		if err := os.WriteFile(filepath.Join(root, file), []byte(data), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	git := func(args ...string) string {
		t.Helper()
		cmd := exec.Command("git", args...)
		cmd.Dir = root
		cmd.SysProcAttr = proc.PlainSysProcAttr()
		out, err := cmd.CombinedOutput()
		if err != nil {
			t.Fatalf("git %s: %v %s", args[0], err, out)
		}
		return strings.TrimSpace(string(out))
	}
	git("init", "--quiet")
	write("fixture/journeys.toml", head)
	write("shared.go", "package shared\n")
	git("add", "--", "fixture/journeys.toml", "shared.go")
	git("-c", "user.name=Fixture", "-c", "user.email=journey@example.invalid", "commit", "-qm", "Nested fixture")
	record := gateoutput.Record{Commit: git("rev-parse", "HEAD"), Tree: git("rev-parse", "HEAD^{tree}")}
	if err := checkCheckout(dir, []string{"-"}, record); err != nil {
		t.Fatal(err)
	}
	write("other.go", "package other\n")
	if err := checkCheckout(dir, []string{"-"}, record); err == nil {
		t.Fatal("untracked sibling accepted")
	}
	if err := os.Remove(filepath.Join(root, "other.go")); err != nil {
		t.Fatal(err)
	}
	write("shared.go", "package changed\n")
	if err := checkCheckout(dir, []string{"-"}, record); err == nil {
		t.Fatal("modified shared source accepted")
	}
}
