//go:build !unix

package e2e

import (
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"testing"
)

type Account struct {
	Name string
	UID  int
	GID  int
	Home string
	lock *os.File

	tester bool
}

func claimAccount(t testing.TB) *Account {
	t.Helper()
	pool := accountPool(t)
	entry, err := user.Current()
	if err != nil {
		t.Fatalf("current account: %v", err)
	}
	if !slices.ContainsFunc(pool, func(name string) bool { return strings.EqualFold(name, entry.Username) }) {
		t.Fatal("BLOCKED: the signed-in session does not belong to an enrolled test account")
	}
	lock, err := claimSessionLease(filepath.Join(os.TempDir(), product.TempPrefix+"account.lock"))
	if err != nil {
		t.Fatalf("BLOCKED: test account unavailable: %v", err)
	}
	return &Account{Name: entry.Username, Home: entry.HomeDir, lock: lock}
}

func (a *Account) release() {
	if a.lock != nil {
		a.lock.Close()
		a.lock = nil
	}
}

func (a *Account) StateRoot() string {
	if a.tester {
		return testerStateRoot(a.Home)
	}
	return filepath.Join(os.Getenv("LOCALAPPDATA"), product.Vendor, product.Name)
}

func (a *Account) apply(cmd *exec.Cmd, newSession bool) {}

func (a *Account) own(root string) {}

func (a *Account) Switched() bool { return false }

func processAlive(pid int) bool {
	if pid <= 0 {
		return false
	}
	process, err := os.FindProcess(pid)
	if err != nil {
		return false
	}
	process.Release()
	return true
}

func signalProcess(pid int, sig syscall.Signal) error {
	process, err := os.FindProcess(pid)
	if err != nil {
		return err
	}
	return process.Kill()
}

func killGroup(pid int) {
	if process, err := os.FindProcess(pid); err == nil {
		process.Kill()
	}
}

func describeAccount(a *Account) string { return a.Name }

func lookupAccountFor(name string) (*Account, error) {
	return nil, os.ErrNotExist
}
