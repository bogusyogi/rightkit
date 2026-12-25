// Package store takes care of one local SQLite analytics database: opening it
// to write and to read, the lock around it, its snapshots, and its restore when
// it is damaged. The product brings the tables and fills them from its sources.
// The rules are in GATE-LEGION-TELEMETRY-SPEC.md, sections A1, C5 and C6.
//
// No hook and no build may import this package.
package store

import (
	"context"
	"database/sql"
	"database/sql/driver"
	"encoding/binary"
	"errors"
	"fmt"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"time"

	"modernc.org/sqlite"
)

// Store is one product's analytics database. It must be one that the product
// can fill again from its sources: a damaged one is replaced. A process has one
// session of a database open at a time.
type Store struct {
	Path    string
	Version int    // the version of the product's tables, from 1
	Schema  string // makes the tables in an empty database

	// Upgrade brings the tables of an older version to Version. It runs in the
	// transaction that also records the version. Without it older tables are refused.
	Upgrade func(ctx context.Context, tx *sql.Tx, from int) error

	// Fill reads what is new in the product's sources. Only a sync and a restore
	// call it, after the tables are there and outside any transaction. It begins
	// and ends its own, as many as it needs: each commits rows together with the
	// cursors that say they were read, so that a killed sync keeps what it
	// finished and a snapshot never holds one without the other.
	Fill func(ctx context.Context, db *sql.DB) error

	SnapshotEvery time.Duration    // a day when 0
	Now           func() time.Time // time.Now when nil

	step func(string) // tests stop a restore here
}

// Errors a caller tells apart.
var (
	ErrNone        = errors.New("there is no database yet: run a sync first")
	ErrNewer       = errors.New("the database was made by a newer version: nothing was read or written")
	ErrMaintenance = errors.New("maintenance of the database is unfinished: run a sync to finish it")
	ErrInUse       = errors.New("another program has the database open: nothing was changed")
)

// Session is an open database under the shared lock. Close gives both back.
type Session struct {
	DB       *sql.DB
	Snapshot bool      // it is a snapshot, not the live database
	At       time.Time // when the snapshot was made
	lock     *fileLock
}

func (s *Session) Close() error { return errors.Join(s.DB.Close(), s.lock.release()) }

// Report is what a sync did beside filling the tables.
type Report struct {
	Recovered       string   // how an interrupted restore was ended
	Restored        *Restore // the database was damaged and was replaced
	SnapshotMade    bool
	SnapshotProblem error // the sync is good, but no snapshot could be made
}

func (s *Store) base() string       { return strings.TrimSuffix(s.Path, filepath.Ext(s.Path)) }
func (s *Store) lockPath() string   { return s.base() + ".lock" }
func (s *Store) intentPath() string { return s.base() + ".intent.json" }

// SnapshotDir holds the snapshots, QuarantineDir what a restore moved away.
func (s *Store) SnapshotDir() string   { return s.base() + ".snapshots" }
func (s *Store) QuarantineDir() string { return s.base() + ".quarantine" }

func (s *Store) now() time.Time {
	if s.Now != nil {
		return s.Now()
	}
	return time.Now()
}

func (s *Store) reach(place string) {
	if s.step != nil {
		s.step(place)
	}
}

// Sync opens the database, making it when there is none, and fills it. It first
// ends an interrupted restore, and restores a database that is damaged. The
// session stays open so that a query can follow.
func (s *Store) Sync(ctx context.Context) (*Session, Report, error) {
	var report Report
	if err := os.MkdirAll(filepath.Dir(s.Path), 0o700); err != nil {
		return nil, report, err
	}
	for restored := false; ; {
		lock, err := takeLock(ctx, s.lockPath(), shared, true)
		if err != nil {
			return nil, report, err
		}
		if exists(s.intentPath()) {
			if err = errors.Join(lock.release(), s.alone(ctx, func() error { return s.recover(&report) })); err != nil {
				return nil, report, err
			}
			continue
		}
		var db *sql.DB
		if err = s.lost(); err == nil {
			db, err = s.openToWrite(ctx, s.Path)
		}
		if err == nil {
			if err = s.Fill(ctx, db); err == nil {
				report.SnapshotMade, report.SnapshotProblem = s.snapshotWhenDue(ctx, db)
				return &Session{DB: db, lock: lock}, report, nil
			}
			err = errors.Join(err, db.Close())
		}
		if err = errors.Join(err, lock.release()); KindOf(err) != Damaged || restored {
			return nil, report, err
		}
		found := err
		if err = s.alone(ctx, func() error { return s.restore(ctx, found, &report) }); err != nil {
			return nil, report, err
		}
		restored = true
	}
}

var errLost = errors.New("the database is gone or empty, and there are snapshots of it")

// lost says that a database that was there is not. A new empty one would hide
// what only the snapshots still hold, until they too are replaced.
func (s *Store) lost() error {
	info, err := os.Stat(s.Path)
	if err == nil && info.Size() > 0 {
		return nil
	} else if err != nil && !errors.Is(err, os.ErrNotExist) {
		return err
	}
	all, err := s.snapshots()
	if err == nil && len(all) > 0 {
		return errLost
	}
	return err
}

// Read opens the database for queries and writes nothing: no file is made and
// none is changed. The live database is opened only when both files beside it
// are there, because SQLite would make them otherwise, and only when it is not
// empty, because SQLite would remove them then. Else the newest snapshot answers.
func (s *Store) Read(ctx context.Context) (*Session, error) {
	lock, err := takeLock(ctx, s.lockPath(), shared, false)
	if errors.Is(err, os.ErrNotExist) {
		return nil, ErrNone
	} else if err != nil {
		return nil, err
	}
	session, err := s.read(ctx)
	if err != nil {
		return nil, errors.Join(err, lock.release())
	}
	session.lock = lock
	return session, nil
}

func (s *Store) read(ctx context.Context) (*Session, error) {
	if exists(s.intentPath()) {
		return nil, ErrMaintenance
	}
	info, err := os.Stat(s.Path)
	if err != nil && !errors.Is(err, os.ErrNotExist) {
		return nil, err
	}
	there := err == nil && info.Size() > 0
	if there && exists(s.Path+"-wal") && exists(s.Path+"-shm") {
		db, err := s.openToRead(ctx, s.Path, "&readonly_shm=1")
		if err != nil {
			return nil, err
		}
		return &Session{DB: db}, nil
	}
	all, err := s.snapshots()
	if err != nil {
		return nil, err
	}
	if len(all) == 0 && !there {
		return nil, ErrNone
	} else if len(all) == 0 {
		return nil, fmt.Errorf("the files beside %s are missing and there is no snapshot: run a sync first", s.Path)
	}
	db, err := s.openToRead(ctx, all[0].path, "")
	if err != nil {
		return nil, err
	}
	return &Session{DB: db, Snapshot: true, At: all[0].at}, nil
}

func open(path, how string) (*sql.DB, error) {
	at := url.URL{Scheme: "file", Opaque: (&url.URL{Path: filepath.ToSlash(path)}).EscapedPath()}
	db, err := sql.Open("sqlite", at.String()+"?_pragma=busy_timeout(2000)&_pragma=foreign_keys(1)"+how)
	if err == nil {
		db.SetMaxOpenConns(1)
	}
	return db, err
}

func (s *Store) openToRead(ctx context.Context, path, how string) (*sql.DB, error) {
	db, err := open(path, "&mode=ro"+how)
	if err != nil {
		return nil, err
	}
	var version int
	if err = db.QueryRowContext(ctx, "pragma user_version").Scan(&version); err == nil && version != s.Version {
		err = fmt.Errorf("the database has tables of version %d, and this program reads version %d: run a sync", version, s.Version)
		if version > s.Version {
			err = ErrNewer
		}
	}
	if err != nil {
		return nil, errors.Join(err, db.Close())
	}
	return db, nil
}

// openToWrite opens a database and makes or upgrades its tables. The files
// beside it stay when it is closed, so that a later Read finds them; the limit
// of 0 empties the -wal then.
func (s *Store) openToWrite(ctx context.Context, path string) (*sql.DB, error) {
	if versionOf(ctx, path) > s.Version {
		return nil, ErrNewer // opening it to write could already change it
	}
	// SQLite gives the files beside it the rights of the database.
	f, err := os.OpenFile(path, os.O_CREATE|os.O_RDWR, 0o600)
	if err != nil {
		return nil, err
	}
	if err = f.Close(); err != nil {
		return nil, err
	}
	db, err := open(path, "&_txlock=immediate")
	if err != nil {
		return nil, err
	}
	// This comes before anything reads the file: a connection that finds damage
	// and closes would delete the files beside it otherwise.
	err = keepSideFiles(ctx, db, 1)
	for _, set := range []string{"journal_mode = wal", "synchronous = normal", "journal_size_limit = 0"} {
		if err == nil {
			_, err = db.ExecContext(ctx, "pragma "+set)
		}
	}
	if err == nil {
		err = s.prepare(ctx, db)
	}
	if err != nil {
		return nil, errors.Join(err, db.Close())
	}
	return db, nil
}

func (s *Store) prepare(ctx context.Context, db *sql.DB) error {
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	var version int
	if err = tx.QueryRowContext(ctx, "pragma user_version").Scan(&version); err != nil {
		return err
	}
	switch {
	case version == s.Version:
		return nil
	case version > s.Version:
		return ErrNewer
	case version == 0:
		_, err = tx.ExecContext(ctx, s.Schema)
	case s.Upgrade == nil:
		err = fmt.Errorf("the database has tables of version %d, and this program cannot bring them to version %d", version, s.Version)
	default:
		err = s.Upgrade(ctx, tx, version)
	}
	if err != nil {
		return err
	}
	if _, err = tx.ExecContext(ctx, fmt.Sprintf("pragma user_version = %d", s.Version)); err != nil {
		return err
	}
	return tx.Commit()
}

// versionOf looks up user_version and changes nothing, 0 when it cannot tell.
// The newest one may still be in the -wal, so SQLite is asked where it can be.
func versionOf(ctx context.Context, path string) int {
	version := headerVersion(path)
	if !exists(path+"-wal") || !exists(path+"-shm") {
		return version
	}
	db, err := open(path, "&mode=ro&readonly_shm=1")
	if err != nil {
		return version
	}
	defer db.Close()
	var live int
	if db.QueryRowContext(ctx, "pragma user_version").Scan(&live) == nil {
		version = live
	}
	return version
}

// headerVersion reads user_version from the file itself.
func headerVersion(path string) int {
	f, err := os.Open(path)
	if err != nil {
		return 0
	}
	defer f.Close()
	head := make([]byte, 64)
	if n, _ := f.ReadAt(head, 0); n < len(head) || !strings.HasPrefix(string(head), "SQLite format 3\x00") {
		return 0
	}
	return int(int32(binary.BigEndian.Uint32(head[60:])))
}

// keepSideFiles tells SQLite whether the -wal and -shm files stay when the last
// connection closes. It holds for the connection, and there is only one.
func keepSideFiles(ctx context.Context, db *sql.DB, keep int) error {
	return onConn(ctx, db, func(c any) error {
		control, ok := c.(sqlite.FileControl)
		if !ok {
			return errors.New("the SQLite driver cannot keep the -wal file")
		}
		_, err := control.FileControlPersistWAL("main", keep)
		return err
	})
}

func onConn(ctx context.Context, db *sql.DB, do func(any) error) error {
	conn, err := db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	err = conn.Raw(do)
	if errors.Is(err, driver.ErrBadConn) {
		return errors.New("the connection to the database was lost")
	}
	return err
}

func exists(path string) bool {
	_, err := os.Lstat(path)
	return err == nil
}
