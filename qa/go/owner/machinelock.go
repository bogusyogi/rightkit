package owner

import (
	"os"
	"strconv"
	"sync"
)

// MachineLock keeps the journeys of one test program alone on the machine: they act on the installed app's data. The
// tests of the program share it, and the last one to end releases it. Declare one per program and set both fields.
type MachineLock struct {
	// Dir is the lock directory, the same for every program of the app.
	Dir string
	// HolderEnv names the variable by which a test program tells a child of its own that it already holds the lock:
	// the parent's process id. Such a child passes.
	HolderEnv string

	mu    sync.Mutex
	lock  *RunLock
	users int
}

// Hold takes the lock for t until t ends. It does not wait: the test fails when another program holds it.
func (m *MachineLock) Hold(t interface {
	TB
	Name() string
	Cleanup(func())
}) {
	t.Helper()
	if os.Getenv(m.HolderEnv) == strconv.Itoa(os.Getppid()) {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.users == 0 {
		options := DefaultLockOptions()
		options.Timeout = 0
		lock, err := AcquireRunLock(m.Dir, t.Name(), options)
		if err != nil {
			t.Fatalf("not started: another journey holds this machine; run the packages one at a time with go test -p 1: %v", err)
		}
		m.lock = lock
	}
	m.users++
	t.Cleanup(func() {
		m.mu.Lock()
		defer m.mu.Unlock()
		if m.users--; m.users == 0 {
			m.lock.Release()
		}
	})
}
