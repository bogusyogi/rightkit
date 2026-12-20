package owner

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"time"
)

// Run lock (lock.rs): one QA run per lock directory. A lock is reclaimed only when its owner is
// provably gone (pid dead, or the pid now belongs to a different process); a live owner is never
// displaced however long its run takes. Age applies only to a lock directory that never received
// an owner record (a crash between mkdir and the owner write).

// RunOwner is the owner.json of a lock directory.
type RunOwner struct {
	Label       string `json:"label"`
	Pid         uint32 `json:"pid"`
	Token       string `json:"token"`
	StartedAt   string `json:"started_at"`
	StartedAtMS int64  `json:"started_at_ms"`
	// Fingerprint is the owner's command line at acquisition; it guards against pid reuse.
	Fingerprint *string `json:"fingerprint"`
}

// LockOptions are the waits of AcquireRunLock.
type LockOptions struct {
	Timeout time.Duration
	// Stale is only for a lock directory with no readable owner record: how long before it counts
	// as abandoned. Never applied to a lock whose owner is alive.
	Stale time.Duration
	Poll  time.Duration
}

// DefaultLockOptions is LockOptions::default: 120 s timeout, 60 s stale, 250 ms poll.
func DefaultLockOptions() LockOptions {
	return LockOptions{Timeout: 120 * time.Second, Stale: 60 * time.Second, Poll: 250 * time.Millisecond}
}

// RunLock is a held run lock.
type RunLock struct {
	Owner    RunOwner
	dir      string
	released bool
}

// newUUID is util::new_id: a random version-4 UUID in hyphenated lowercase form.
func newUUID() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = b[6]&0x0f | 0x40
	b[8] = b[8]&0x3f | 0x80
	h := hex.EncodeToString(b[:])
	return h[0:8] + "-" + h[8:12] + "-" + h[12:16] + "-" + h[16:20] + "-" + h[20:32]
}

// nowISO is util::now_iso: RFC 3339 UTC, fractional seconds only when non-zero and without
// trailing zeros, `Z` suffix.
func nowISO() string {
	return time.Now().UTC().Format("2006-01-02T15:04:05.999999999") + "Z"
}

// ownerAlive is lock::owner_alive: the owner's pid runs and still has the command line recorded
// at acquisition.
func ownerAlive(o RunOwner) bool {
	if !processAlive(o.Pid) {
		return false
	}
	if o.Fingerprint != nil {
		if now, ok := processFingerprint(o.Pid); ok {
			return *o.Fingerprint == now
		}
	}
	return true
}

// AcquireRunLock is lock::acquire: take lockDir, waiting up to opts.Timeout while a live run holds it.
func AcquireRunLock(lockDir, label string, opts LockOptions) (*RunLock, error) {
	return acquireRunLockWith(lockDir, label, opts, ownerAlive)
}

func acquireRunLockWith(lockDir, label string, opts LockOptions, alive func(RunOwner) bool) (*RunLock, error) {
	ownerPath := filepath.Join(lockDir, "owner.json")
	waitingSince := time.Now()
	label = strings.TrimSpace(label)
	if label == "" {
		label = "qa-run"
	}
	self := uint32(os.Getpid())
	owner := RunOwner{Label: label, Pid: self, Token: newUUID(), StartedAt: nowISO(), StartedAtMS: time.Now().UnixMilli()}
	if fp, ok := processFingerprint(self); ok {
		owner.Fingerprint = &fp
	}
	if err := os.MkdirAll(filepath.Dir(lockDir), 0o755); err != nil {
		return nil, &Error{Msg: err.Error(), Cause: err}
	}
	for {
		err := os.Mkdir(lockDir, 0o755)
		if err == nil {
			tmp := filepath.Join(lockDir, "owner.json.tmp-"+owner.Token)
			body, merr := json.MarshalIndent(owner, "", "  ")
			if merr != nil {
				return nil, &Error{Msg: merr.Error(), Cause: merr}
			}
			if werr := os.WriteFile(tmp, body, 0o644); werr != nil {
				return nil, &Error{Msg: werr.Error(), Cause: werr}
			}
			if rerr := os.Rename(tmp, ownerPath); rerr != nil {
				return nil, &Error{Msg: rerr.Error(), Cause: rerr}
			}
			return &RunLock{Owner: owner, dir: lockDir}, nil
		}
		if !os.IsExist(err) {
			_ = os.RemoveAll(lockDir)
			return nil, &Error{Msg: err.Error(), Cause: err}
		}
		current, have := readRunOwner(ownerPath)
		var reclaim bool
		if have {
			reclaim = !alive(current)
		} else {
			age := time.Duration(0)
			if fi, serr := os.Stat(lockDir); serr == nil {
				if a := time.Since(fi.ModTime()); a > 0 {
					age = a
				}
			}
			reclaim = age > opts.Stale
		}
		if reclaim {
			observed := ""
			if have {
				observed = current.Token
			}
			reclaimLockDir(lockDir, observed, have)
			continue
		}
		if time.Since(waitingSince) >= opts.Timeout {
			who, pid := "unknown", "unknown"
			if have {
				who, pid = current.Label, itoa(current.Pid)
			}
			return nil, errf("timed out waiting for QA run lock held by %s pid %s", who, pid)
		}
		time.Sleep(opts.Poll)
	}
}

// reclaimLockDir atomically moves the observed-dead lock aside, then deletes it. The rename has
// one winner; if what moved turns out to be a different owner's fresh lock it is put back.
func reclaimLockDir(lockDir, observed string, observedKnown bool) {
	base := strings.TrimSuffix(lockDir, filepath.Ext(lockDir))
	tomb := base + ".reclaimed-" + newUUID()
	if os.Rename(lockDir, tomb) != nil {
		return
	}
	if moved, ok := readRunOwner(filepath.Join(tomb, "owner.json")); ok && (!observedKnown || moved.Token != observed) {
		_ = os.Rename(tomb, lockDir)
		return
	}
	_ = os.RemoveAll(tomb)
}

func readRunOwner(path string) (RunOwner, bool) {
	b, err := os.ReadFile(path)
	if err != nil {
		return RunOwner{}, false
	}
	var o RunOwner
	if json.Unmarshal(b, &o) != nil || o.Token == "" {
		return RunOwner{}, false
	}
	return o, true
}

// Release removes the lock only if this run still owns it.
func (l *RunLock) Release() {
	if l == nil || l.released {
		return
	}
	l.released = true
	if o, ok := readRunOwner(filepath.Join(l.dir, "owner.json")); ok && o.Token == l.Owner.Token {
		_ = os.RemoveAll(l.dir)
	}
}
