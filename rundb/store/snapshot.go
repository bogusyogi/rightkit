package store

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"

	"modernc.org/sqlite"

	"github.com/bogusyogi/rightkit/rundb"
)

const (
	keptSnapshots = 2
	snapshotName  = "20060102T150405.000Z"
	unfinished    = ".part"
)

type snapshot struct {
	path string
	at   time.Time
}

// snapshots lists the verified snapshots, newest first. One gets its name only
// after it was checked. One with a date in the future was made while the clock was
// wrong: nobody knows how old it is, so it comes last.
func (s *Store) snapshots() ([]snapshot, error) {
	entries, err := os.ReadDir(s.SnapshotDir())
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	} else if err != nil {
		return nil, err
	}
	var all []snapshot
	for _, e := range entries {
		at, err := time.Parse(snapshotName, strings.TrimSuffix(e.Name(), ".db"))
		if err == nil && e.Type().IsRegular() && strings.HasSuffix(e.Name(), ".db") {
			all = append(all, snapshot{filepath.Join(s.SnapshotDir(), e.Name()), at})
		}
	}
	now := s.now()
	slices.SortFunc(all, func(a, b snapshot) int {
		if wrong := a.at.After(now); wrong != b.at.After(now) {
			if wrong {
				return 1
			}
			return -1
		}
		return b.at.Compare(a.at)
	})
	return all, nil
}

// OldestSnapshot is when the older of the kept snapshots was made, and false
// when there are not two whose dates can be right. A source may be cleaned up only when that one holds it.
func (s *Store) OldestSnapshot() (time.Time, bool, error) {
	all, err := s.snapshots()
	if err != nil || len(all) < keptSnapshots || all[keptSnapshots-1].at.After(s.now()) {
		return time.Time{}, false, err
	}
	return all[keptSnapshots-1].at, true, nil
}

func (s *Store) snapshotWhenDue(ctx context.Context, db *sql.DB) (bool, error) {
	every := s.SnapshotEvery
	if every == 0 {
		every = 24 * time.Hour
	}
	all, err := s.snapshots()
	if err != nil {
		return false, err
	}
	now := s.now().UTC()
	if len(all) > 0 {
		if age := now.Sub(all[0].at); age >= 0 && age < every {
			return false, nil
		}
	}
	err = s.snapshot(ctx, db, now)
	return err == nil, err
}

// snapshot copies the whole database at one point in time. The copy is made
// standalone, checked, and then named. After that all but the newest two go.
func (s *Store) snapshot(ctx context.Context, db *sql.DB, at time.Time) (err error) {
	if err = os.MkdirAll(s.SnapshotDir(), 0o700); err != nil {
		return err
	}
	part := filepath.Join(s.SnapshotDir(), rundb.NewID()+unfinished)
	defer func() {
		if err != nil {
			err = errors.Join(err, removeDatabase(part))
		}
	}()
	f, err := os.OpenFile(part, os.O_CREATE|os.O_EXCL|os.O_RDWR, 0o600)
	if err != nil {
		return err
	}
	if err = f.Close(); err != nil {
		return err
	}
	if err = onConn(ctx, db, func(c any) error {
		from, ok := c.(interface {
			NewBackup(string) (*sqlite.Backup, error)
		})
		if !ok {
			return errors.New("the SQLite driver cannot make a backup")
		}
		backup, err := from.NewBackup(part)
		if err != nil {
			return err
		}
		for more := true; more && err == nil; {
			if more, err = backup.Step(1024); err == nil {
				err = ctx.Err()
			}
		}
		return errors.Join(err, backup.Finish())
	}); err != nil {
		return err
	}
	if err = standalone(ctx, part); err != nil {
		return err
	}
	if err = s.verify(ctx, part); err != nil {
		return err
	}
	if err = keepFile(part); err != nil {
		return err
	}
	if err = os.Rename(part, filepath.Join(s.SnapshotDir(), at.Format(snapshotName)+".db")); err != nil {
		return err
	}
	if err = keepFolder(s.SnapshotDir()); err != nil {
		return err
	}
	return s.pruneSnapshots()
}

func (s *Store) pruneSnapshots() error {
	all, err := s.snapshots()
	if err != nil {
		return err
	}
	for _, old := range all[min(len(all), keptSnapshots):] {
		// A query of another program may still read it: Windows refuses then, and the next one is tried again.
		_ = os.Remove(old.path)
	}
	// What a killed sync left. One that is being made is younger.
	entries, err := os.ReadDir(s.SnapshotDir())
	if err != nil {
		return err
	}
	for _, e := range entries {
		info, err := e.Info()
		if err == nil && strings.Contains(e.Name(), unfinished) && time.Since(info.ModTime()) > 24*time.Hour {
			_ = os.Remove(filepath.Join(s.SnapshotDir(), e.Name()))
		}
	}
	return nil
}

// standalone puts a closed database into rollback-journal mode, so that it is
// one file and opens without another beside it.
func standalone(ctx context.Context, path string) error {
	db, err := open(path, "")
	if err != nil {
		return err
	}
	var mode string
	err = db.QueryRowContext(ctx, "pragma journal_mode = delete").Scan(&mode)
	if err == nil && mode != "delete" {
		err = fmt.Errorf("the database stays in %s mode", mode)
	}
	return errors.Join(err, db.Close())
}

// verify opens a standalone database without writing and lets SQLite check it.
// Its tables may be of an older version. A file without any passes that check,
// and is no snapshot.
func (s *Store) verify(ctx context.Context, path string) error {
	db, err := open(path, "&mode=ro")
	if err != nil {
		return err
	}
	var version int
	if err = db.QueryRowContext(ctx, "pragma user_version").Scan(&version); err == nil && version > s.Version {
		err = ErrNewer
	}
	if err == nil && version == 0 {
		err = fmt.Errorf("%w: it has no tables", errIntegrity)
	}
	if err == nil {
		err = integrity(ctx, db)
	}
	return errors.Join(err, db.Close())
}

var errIntegrity = errors.New("the database does not pass SQLite's integrity check")

func integrity(ctx context.Context, db *sql.DB) error {
	var says string
	if err := db.QueryRowContext(ctx, "pragma integrity_check(1)").Scan(&says); err != nil {
		return err
	}
	if says != "ok" {
		return fmt.Errorf("%w: %s", errIntegrity, rundb.Cut(rundb.Redact(says), 200))
	}
	return nil
}

// keepFile makes what was written to a file last through a power loss.
func keepFile(path string) error {
	f, err := os.OpenFile(path, os.O_RDWR, 0)
	if err != nil {
		return err
	}
	return errors.Join(f.Sync(), f.Close())
}

var sideFiles = []string{"-wal", "-shm", "-journal"}

// removeDatabase removes an unfinished copy that this package made.
func removeDatabase(path string) error {
	var problems []error
	for _, name := range append([]string{""}, sideFiles...) {
		if err := os.Remove(path + name); err != nil && !errors.Is(err, os.ErrNotExist) {
			problems = append(problems, err)
		}
	}
	return errors.Join(problems...)
}
