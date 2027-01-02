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

// A tester engine never opens the machine's credential store: with this set it
// reads a provider key from the sandbox environment, as a host with no store
// does, so a journey's made-up key reaches it and the owner's keys do not.
const testerNoStore = "RIGHTKIT_NO_KEYCHAIN"

func testerEnv(account *Account) map[string]string {
	if account == nil || !account.tester {
		return nil
	}
	return map[string]string{testerNoStore: "1"}
}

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
