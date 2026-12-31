//go:build unix

package e2e

import (
	"fmt"
	"os"
	"os/exec"
	"os/user"
	"path/filepath"
	"strconv"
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

	tester bool
}

func lookupAccount(name string) (*Account, error) {
	entry, err := user.Lookup(name)
	if err != nil {
		return nil, err
	}
	uid, err := strconv.Atoi(entry.Uid)
	if err != nil {
		return nil, err
	}
	gid, err := strconv.Atoi(entry.Gid)
	if err != nil {
		return nil, err
	}
	return &Account{Name: name, UID: uid, GID: gid, Home: entry.HomeDir}, nil
}

func claimAccount(t testing.TB) *Account {
	t.Helper()
	pool := accountPool(t)
	accounts := make([]*Account, 0, len(pool))
	seen := map[int]bool{}
	for _, name := range pool {
		a, err := lookupAccount(name)
		if err != nil || a.UID <= 0 || a.GID < 0 || !filepath.IsAbs(a.Home) || a.Home == "/" {
			t.Fatalf("BLOCKED: %s must name unprivileged test accounts with a home", product.AccountsVariable)
		}
		if seen[a.UID] {
			t.Fatalf("BLOCKED: %s contains the same account twice", product.AccountsVariable)
		}
		seen[a.UID] = true
		a.switched = a.UID != os.Geteuid()
		if a.switched && os.Geteuid() != 0 {
			continue
		}
		accounts = append(accounts, a)
	}
	if len(accounts) == 0 {
		t.Fatal("BLOCKED: no enrolled test account is available in this session")
	}
	deadline := time.Now().Add(2 * time.Minute)
	if d, ok := t.(interface{ Deadline() (time.Time, bool) }); ok {
		if end, set := d.Deadline(); set && end.Before(deadline) {
			deadline = end.Add(-time.Second)
		}
	}
	for {
		for _, account := range accounts {
			file, err := claimSessionLease(filepath.Join(os.TempDir(), product.TempPrefix+"account-"+strconv.Itoa(account.UID)+".lock"))
			if err != nil {
				if err != syscall.EWOULDBLOCK {
					t.Fatalf("BLOCKED: lock test account: %v", err)
				}
				continue
			}
			account.lock = file
			return account
		}
		if !time.Now().Before(deadline) {
			t.Fatal("BLOCKED: no test account came free before the lease deadline")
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
	if a.tester {
		return testerStateRoot(a.Home)
	}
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

func claimSessionLease(path string) (*os.File, error) {
	file, err := os.OpenFile(path, os.O_CREATE|os.O_RDWR|syscall.O_NOFOLLOW, 0o600)
	if err != nil {
		return nil, err
	}
	if err := syscall.Flock(int(file.Fd()), syscall.LOCK_EX|syscall.LOCK_NB); err != nil {
		file.Close()
		return nil, err
	}
	return file, nil
}
