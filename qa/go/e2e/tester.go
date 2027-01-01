package e2e

import (
	"context"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
)

// A tester engine keeps its state under the data folder its environment
// names, so a sandbox home isolates it without a second account. Only the
// engine's own answer proves that: a shipped engine refuses the question and
// keeps the enrolled-account rule.
const testerQuestion = "--tester-identity"

func claimTester(t testing.TB) *Account {
	t.Helper()
	if product.TesterName == "" || product.TesterState == "" {
		return nil
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, Binary(), testerQuestion)
	cmd.Env = []string{}
	out, err := cmd.Output()
	if err != nil || strings.TrimSpace(string(out)) != product.TesterName {
		return nil
	}
	return &Account{Name: product.TesterName, tester: true}
}

func (a *Account) Tester() bool { return a.tester }

func testerStateRoot(home string) string {
	data := filepath.Join(".local", "share")
	switch runtime.GOOS {
	case "windows":
		data = filepath.Join("AppData", "Local")
	case "darwin":
		data = filepath.Join("Library", "Application Support")
	}
	return filepath.Join(home, data, filepath.FromSlash(product.TesterState))
}
