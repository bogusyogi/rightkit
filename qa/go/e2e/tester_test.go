package e2e

import (
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func answering(t *testing.T, name string) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "engine.sh")
	body := "#!/bin/sh\necho " + name + "\n"
	if runtime.GOOS == "windows" {
		path = filepath.Join(t.TempDir(), "engine.cmd")
		body = "@echo " + name + "\r\n"
	}
	if err := os.WriteFile(path, []byte(body), 0o755); err != nil {
		t.Fatal(err)
	}
	return path
}

func withEngine(t *testing.T, path string, value Product) {
	t.Helper()
	before, binary := product, binaryPath
	t.Cleanup(func() { product, binaryPath = before, binary })
	product, binaryPath = value, path
}

func TestAnEngineThatNamesItselfATesterNeedsNoAccount(t *testing.T) {
	withEngine(t, answering(t, "app-dev"), Product{TesterName: "app-dev", TesterState: "Vendor/app-dev/state"})
	account := claimTester(t)
	if account == nil || !account.Tester() {
		t.Fatal("the tester engine was not recognised")
	}
	account.Home = t.TempDir()
	root := account.StateRoot()
	if !strings.HasPrefix(root, account.Home) || !strings.HasSuffix(filepath.ToSlash(root), "Vendor/app-dev/state") {
		t.Fatalf("the tester state root %s is not under the sandbox home", root)
	}
}

func TestAnEngineThatAnswersAnotherNameKeepsTheAccountRule(t *testing.T) {
	withEngine(t, answering(t, "app"), Product{TesterName: "app-dev", TesterState: "Vendor/app-dev/state"})
	if claimTester(t) != nil {
		t.Fatal("an engine that is not the tester was admitted without an account")
	}
}

func TestAProductWithoutATesterKeepsTheAccountRule(t *testing.T) {
	withEngine(t, answering(t, "app-dev"), Product{})
	if claimTester(t) != nil {
		t.Fatal("a product that names no tester was admitted without an account")
	}
}
