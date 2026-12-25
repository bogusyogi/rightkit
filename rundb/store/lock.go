package store

import (
	"context"
	"errors"
	"os"
	"time"
)

const (
	shared    = false
	exclusive = true
)

const (
	lockPatience  = 5 * time.Second // for a restore of another program to end
	alonePatience = 2 * time.Second // for queries of other programs to end
	lockPause     = 20 * time.Millisecond
)

var errHeld = errors.New("the lock is held")

// fileLock is a lock of the operating system on a file. The system releases it
// when its process dies.
type fileLock struct{ f *os.File }

func (l *fileLock) release() error {
	if l == nil || l.f == nil {
		return nil
	}
	err := l.f.Close()
	l.f = nil
	return err
}

// takeLock waits a bounded time. Only a sync may make the lock file.
func takeLock(ctx context.Context, path string, alone, create bool) (*fileLock, error) {
	how, patience := os.O_RDONLY, lockPatience
	if create {
		how = os.O_CREATE | os.O_RDWR
	}
	if alone {
		patience = alonePatience
	}
	f, err := os.OpenFile(path, how, 0o600)
	if err != nil {
		return nil, err
	}
	for until := time.Now().Add(patience); ; {
		err := tryLock(f, alone)
		if err == nil {
			return &fileLock{f}, nil
		}
		if !errors.Is(err, errHeld) {
			return nil, errors.Join(err, f.Close())
		}
		if time.Now().After(until) {
			held := ErrMaintenance
			if alone {
				held = ErrInUse
			}
			return nil, errors.Join(held, f.Close())
		}
		select {
		case <-ctx.Done():
			return nil, errors.Join(ctx.Err(), f.Close())
		case <-time.After(lockPause):
		}
	}
}

// alone does something while no other program has the database open.
func (s *Store) alone(ctx context.Context, do func() error) error {
	lock, err := takeLock(ctx, s.lockPath(), exclusive, true)
	if err != nil {
		return err
	}
	return errors.Join(do(), lock.release())
}
