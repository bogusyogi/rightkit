//go:build !unix

package e2e

import (
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"syscall"
	"testing"
)

type Account struct {
	Name string
	UID  int
	GID  int
	Home string
}

func claimAccount(t testing.TB) *Account {
	t.Helper()
	entry, err := user.Current()
	if err != nil {
		t.Fatalf("current account: %v", err)
	}
	return &Account{Name: entry.Username, Home: entry.HomeDir}
}

func (a *Account) release() {}

func (a *Account) StateRoot() string {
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
	return process.Signal(syscall.Signal(0)) == nil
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
