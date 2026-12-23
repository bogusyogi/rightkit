//go:build unix

package e2e

import (
	"fmt"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

type Account struct {
	Name     string
	UID      int
	GID      int
	Home     string
	switched bool
	lock     *os.File
}

func lookupAccount(name string) (*Account, error) {
	entry, err := user.Lookup(name)
	if err != nil {
		return nil, err
	}
	uid, _ := strconv.Atoi(entry.Uid)
	gid, _ := strconv.Atoi(entry.Gid)
	return &Account{Name: name, UID: uid, GID: gid, Home: entry.HomeDir}, nil
}

func currentAccount() (*Account, error) {
	entry, err := user.Current()
	if err != nil {
		return nil, err
	}
	uid, _ := strconv.Atoi(entry.Uid)
	gid, _ := strconv.Atoi(entry.Gid)
	return &Account{Name: entry.Username, UID: uid, GID: gid, Home: entry.HomeDir}, nil
}

func accountPool() []string {
	var names []string
	for _, name := range strings.Split(os.Getenv(product.AccountsVariable), ",") {
		if name = strings.TrimSpace(name); name != "" {
			names = append(names, name)
		}
	}
	return names
}

func claimAccount(t testing.TB) *Account {
	t.Helper()
	pool := accountPool()
	switched := len(pool) > 0
	if !switched {
		current, err := currentAccount()
		if err != nil {
			t.Fatalf("current account: %v", err)
		}
		pool = []string{current.Name}
	}
	deadline := time.Now().Add(6 * time.Hour)
	for {
		for _, name := range pool {
			path := filepath.Join(os.TempDir(), product.TempPrefix+"account-"+name+".lock")
			file, err := os.OpenFile(path, os.O_CREATE|os.O_RDWR, 0o600)
			if err != nil {
				t.Fatalf("open account lock %s: %v", path, err)
			}
			if err := syscall.Flock(int(file.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
				file.Close()
				continue
			}
			var account *Account
			if switched {
				account, err = lookupAccount(name)
			} else {
				account, err = currentAccount()
			}
			if err != nil {
				file.Close()
				t.Fatalf("account %s: %v", name, err)
			}
			if switched && account.UID == 0 {
				file.Close()
				t.Fatalf("%s names root (%s); the pool must hold unprivileged accounts", product.AccountsVariable, name)
			}
			account.switched = switched
			account.lock = file
			return account
		}
		if time.Now().After(deadline) {
			t.Fatal("no test account came free within six hours")
		}
		time.Sleep(200 * time.Millisecond)
	}
}

func (a *Account) release() {
	if a.lock != nil {
		syscall.Flock(int(a.lock.Fd()), syscall.LOCK_UN)
		a.lock.Close()
		a.lock = nil
	}
}

func (a *Account) StateRoot() string {
	return filepath.Join(a.Home, ".local", "share", product.Vendor, product.Name)
}

func (a *Account) apply(cmd *exec.Cmd, newSession bool) {
	attr := cmd.SysProcAttr
	if attr == nil {
		attr = &syscall.SysProcAttr{}
	}
	if newSession {
		attr.Setsid = true
	}
	if a.switched {
		attr.Credential = &syscall.Credential{Uid: uint32(a.UID), Gid: uint32(a.GID), Groups: []uint32{}}
	}
	cmd.SysProcAttr = attr
}

func (a *Account) own(root string) {
	if !a.switched {
		return
	}
	filepath.Walk(root, func(path string, _ os.FileInfo, err error) error {
		if err == nil {
			os.Lchown(path, a.UID, a.GID)
		}
		return nil
	})
}

func (a *Account) Switched() bool {
	return a.switched
}

func processAlive(pid int) bool {
	if pid <= 0 {
		return false
	}
	return syscall.Kill(pid, 0) == nil
}

func signalProcess(pid int, sig syscall.Signal) error {
	return syscall.Kill(pid, sig)
}

func killGroup(pid int) {
	if pid > 0 {
		syscall.Kill(-pid, syscall.SIGKILL)
	}
}

func describeAccount(a *Account) string {
	return fmt.Sprintf("%s (uid %d)", a.Name, a.UID)
}

func lookupAccountFor(name string) (*Account, error) {
	account, err := lookupAccount(name)
	if err != nil {
		return nil, err
	}
	account.switched = true
	return account, nil
}
