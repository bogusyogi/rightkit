// Package testrun guards a run of an app's tester build: one journey at a time, the owner's data unchanged and no tester
// process left, and a new data folder that the tester proves before anything is typed.
package testrun

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/disposable"
	"github.com/bogusyogi/rightkit/qa/go/owner"
	"github.com/bogusyogi/rightkit/qa/go/vaultscreen"
)

// HoldLock waits for the lock named file in the temp folder and keeps it until the test ends. holder says who holds it.
func HoldLock(t testing.TB, file, holder string) {
	t.Helper()
	lock, err := owner.AcquireRunLock(filepath.Join(os.TempDir(), file), holder, owner.LockOptions{
		Timeout: 60 * time.Minute, Stale: owner.DefaultLockOptions().Stale, Poll: owner.DefaultLockOptions().Poll})
	if err != nil {
		t.Fatalf("take the run lock: %v", err)
	}
	t.Cleanup(lock.Release)
}

// Guard holds, around a tester session: the run lock, and after the session closed the checks that no tester process is
// left and that the owner's data did not change. A tester session never writes that data, so nothing is restored: a
// restore could only undo what the owner saved meanwhile. It is called before the session opens, so its cleanups run
// after the close: the checks, then the lock's release. The close itself fails on a process the app started that is still
// running; the check by name here also sees the engine of an app that crashed before the close, which the close cannot.
func Guard(t testing.TB, config owner.QaConfig, file, holder, exe string) {
	t.Helper()
	HoldLock(t, file, holder)

	name := []string{filepath.Base(exe)}
	left, err := owner.RunningProcesses(name)
	if err != nil {
		t.Fatalf("list the processes: %v", err)
	}
	if len(left) > 0 {
		t.Fatalf("BLOCKED: the tester build is already running (%s); quit it first", strings.Join(left, ", "))
	}

	snapshot, err := config.RequireSnapshot()
	if err != nil {
		t.Fatalf("read [snapshot]: %v", err)
	}
	open, err := owner.RunningProcesses(snapshot.ProcessNames)
	if err != nil {
		t.Fatalf("list the installed app's processes: %v", err)
	}
	if len(open) > 0 {
		t.Fatalf("BLOCKED: the installed app is running (%s), so a change of its data would prove nothing", strings.Join(open, ", "))
	}

	before, err := config.ReadDataState()
	if err != nil {
		t.Fatalf("read the owner's data before the session: %v", err)
	}
	t.Cleanup(func() {
		err := vaultscreen.WaitUntil("no process of the tester build", 10*time.Second, func() (bool, error) {
			left, err := owner.RunningProcesses(name)
			if err == nil && len(left) > 0 {
				err = fmt.Errorf("still running: %s", strings.Join(left, ", "))
			}
			return err == nil, err
		})
		if err != nil {
			t.Errorf("after the close: %v", err)
		}
		after, err := config.ReadDataState()
		if err != nil {
			t.Errorf("read the owner's data after the session: %v", err)
			return
		}
		if changed := before.Changed(after); len(changed) > 0 {
			t.Errorf("the owner's data changed during the journey, by it or by the installed app if it was opened meanwhile:\n%s", strings.Join(changed, "\n"))
		}
	})
}

// NewRun names a new data folder to the tester build in env and returns the name. Every process the test starts
// inherits it, so a close and a second open stay on the same folder.
func NewRun(t *testing.T, env string) string {
	t.Helper()
	run := fmt.Sprintf("run-%x-%d", time.Now().UnixNano(), os.Getpid())
	t.Setenv(env, run)
	return run
}

// ProveFolder is the data folder the tester engine serves for proof's run, `<tester root>/<run>/data`, and ends the test
// unless that is under the tester's own folder.
func ProveFolder(t testing.TB, exe string, proof disposable.TesterProof) string {
	t.Helper()
	data, err := disposable.ProveTester(t, exe, proof)
	if err != nil {
		t.Fatalf("prove the tester build: %v", err)
	}
	if filepath.Base(filepath.Dir(filepath.Dir(data))) != proof.Identity {
		t.Fatalf("BLOCKED: the run's data folder %s is not under the tester's own folder; nothing was typed", data)
	}
	return data
}
