package store

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/rundb"
)

// Restore says how a damaged database was replaced.
type Restore struct {
	Damage     string    // SQLite's own words
	Quarantine string    // where the damaged files are
	SnapshotAt time.Time // the snapshot it began from; zero when it began empty
	Rejected   []string  // snapshots that did not pass their check
}

// Empty says that no snapshot was good: only what the sources still hold is there.
func (r Restore) Empty() bool { return r.SnapshotAt.IsZero() }

// kept is one file as it was before the first move.
type kept struct {
	Name string `json:"name"`
	Size int64  `json:"size"`
	SHA  string `json:"sha256"`
}

// intent is written before the first move, so that a sync after a crash knows
// each file. Names stand for files beside the database.
type intent struct {
	Version     int    `json:"version"`
	Old         []kept `json:"old"`
	Quarantine  string `json:"quarantine"`
	Replacement kept   `json:"replacement"`
}

const intentVersion = 1

// ErrStrange says that a file is neither the old one nor the replacement.
var ErrStrange = errors.New("a file is neither what the database was nor what should replace it: nothing was touched")

func (s *Store) beside(name string) string { return filepath.Join(filepath.Dir(s.Path), name) }
func (s *Store) replacement() string       { return s.base() + ".restored" }

// restore replaces a damaged database with the last good snapshot and what the
// sources hold after its cursors. The caller has the exclusive lock.
func (s *Store) restore(ctx context.Context, found error, report *Report) error {
	if exists(s.intentPath()) {
		return s.recover(report)
	}
	damage := s.confirm(ctx)
	if damage == nil {
		if kind := KindOf(found); kind == Damaged {
			return fmt.Errorf("the database passes SQLite's integrity check, so it was not replaced, but the sync failed: %w", found)
		}
		return nil // another sync restored it while this one waited
	}
	if KindOf(damage) != Damaged {
		return damage
	}
	done := Restore{Damage: rundb.Cut(rundb.Redact(damage.Error()), 300)}
	if err := s.build(ctx, &done); err != nil {
		return errors.Join(err, removeDatabase(s.replacement()))
	}
	s.reach("built")
	var in intent
	in.Version = intentVersion
	in.Quarantine = filepath.Join(filepath.Base(s.QuarantineDir()), s.now().UTC().Format("20060102T150405Z")+"-"+rundb.NewID()[24:])
	// A database that is gone gets an empty file, so that every restore moves one.
	if f, err := os.OpenFile(s.Path, os.O_CREATE|os.O_RDWR, 0o600); err != nil {
		return err
	} else if err = f.Close(); err != nil {
		return err
	}
	for _, side := range append([]string{""}, sideFiles...) {
		if !exists(s.Path + side) {
			continue
		}
		if side != "-shm" { // what is hashed must be the same after a power loss
			if err := keepFile(s.Path + side); err != nil {
				return err
			}
		}
		file, err := look(s.Path + side)
		if err != nil {
			return err
		}
		in.Old = append(in.Old, file)
	}
	var err error
	if in.Replacement, err = look(s.replacement()); err != nil {
		return err
	}
	if err = os.MkdirAll(s.beside(in.Quarantine), 0o700); err != nil {
		return err
	}
	if err = s.writeIntent(in); err != nil {
		return err
	}
	s.reach("intent written")
	if err = s.replace(in); err != nil {
		return err
	}
	done.Quarantine = s.beside(in.Quarantine)
	report.Restored = &done
	return nil
}

// confirm asks SQLite itself whether the database is damaged. An error of a
// source that Fill read is no reason to replace it.
func (s *Store) confirm(ctx context.Context) error {
	if err := s.lost(); err != nil {
		return err
	}
	db, err := s.openToWrite(ctx, s.Path)
	if err != nil {
		return err
	}
	return errors.Join(integrity(ctx, db), db.Close())
}

// build makes the replacement, from the newest snapshot that is good, or empty.
func (s *Store) build(ctx context.Context, done *Restore) error {
	all, err := s.snapshots()
	if err != nil {
		return err
	}
	for _, from := range all {
		err := s.verify(ctx, from.path)
		if err == nil {
			err = s.buildFrom(ctx, from.path)
		}
		if err == nil {
			done.SnapshotAt = from.at
			return nil
		}
		if KindOf(err) != Damaged {
			return err
		}
		done.Rejected = append(done.Rejected, filepath.Base(from.path))
	}
	return s.buildFrom(ctx, "")
}

func (s *Store) buildFrom(ctx context.Context, snapshot string) error {
	path := s.replacement()
	if err := removeDatabase(path); err != nil {
		return err
	}
	if snapshot != "" {
		if err := copyFile(snapshot, path); err != nil {
			return err
		}
	}
	db, err := s.openToWrite(ctx, path)
	if err != nil {
		return err
	}
	if err = s.Fill(ctx, db); err == nil {
		err = integrity(ctx, db)
	}
	if err = errors.Join(err, keepSideFiles(ctx, db, 0), db.Close()); err != nil {
		return err
	}
	if err = standalone(ctx, path); err != nil {
		return err
	}
	return keepFile(path)
}

func (s *Store) writeIntent(in intent) error {
	raw, err := json.MarshalIndent(in, "", "  ")
	if err != nil {
		return err
	}
	part := s.intentPath() + unfinished
	if err = os.WriteFile(part, append(raw, '\n'), 0o600); err != nil {
		return err
	}
	if err = keepFile(part); err != nil {
		return err
	}
	if err = os.Rename(part, s.intentPath()); err != nil {
		return err
	}
	return keepFolder(filepath.Dir(s.Path))
}

// where is what is known of one file of an intent.
type where struct{ home, away bool }

// survey compares every file with the intent and changes nothing.
func (s *Store) survey(in intent) (old []where, waiting, placed bool, err error) {
	is := func(path string, file kept) (bool, bool, error) { // it is there, and it is this one
		got, err := look(path)
		if errors.Is(err, os.ErrNotExist) {
			return false, false, nil
		}
		// SQLite makes the -shm file again from the -wal file and never saves it, so
		// after a power loss it can hold anything.
		return true, strings.HasSuffix(file.Name, "-shm") || got.Size == file.Size && got.SHA == file.SHA, err
	}
	var there bool
	if there, waiting, err = is(s.replacement(), in.Replacement); err != nil {
		return nil, false, false, err
	} else if there && !waiting {
		return nil, false, false, fmt.Errorf("%w (%s)", ErrStrange, s.replacement())
	}
	known := map[string]bool{}
	for i, file := range in.Old {
		var w where
		home, away := s.beside(file.Name), filepath.Join(s.beside(in.Quarantine), file.Name)
		known[home] = true
		if there, w.home, err = is(home, file); err != nil {
			return nil, false, false, err
		} else if there && !w.home {
			if i == 0 {
				_, placed, err = is(home, in.Replacement)
			}
			if err != nil || !placed {
				return nil, false, false, errors.Join(err, fmt.Errorf("%w (%s)", ErrStrange, home))
			}
		}
		if there, w.away, err = is(away, file); err != nil {
			return nil, false, false, err
		} else if there && !w.away || w.home == w.away {
			return nil, false, false, fmt.Errorf("%w (%s)", ErrStrange, away)
		}
		old = append(old, w)
	}
	for _, side := range sideFiles {
		if path := s.Path + side; exists(path) && !known[path] {
			return nil, false, false, fmt.Errorf("%w (%s)", ErrStrange, path)
		}
	}
	return old, waiting, placed, nil
}

// replace finishes the moves of an intent from wherever they stand.
func (s *Store) replace(in intent) error {
	old, waiting, placed, err := s.survey(in)
	if err != nil {
		return err
	}
	if !placed {
		if !waiting {
			if err = s.putBack(in, old); err == nil {
				err = errPutBack
			}
			return err
		}
		for i, file := range in.Old {
			if old[i].away {
				continue
			}
			s.reach("before " + file.Name)
			if err = os.Rename(s.beside(file.Name), filepath.Join(s.beside(in.Quarantine), file.Name)); err != nil {
				// On Windows a program that ignores the lock can hold the file.
				back, _, _, again := s.survey(in)
				if again == nil {
					again = s.putBack(in, back)
				}
				return errors.Join(fmt.Errorf("the damaged database could not be moved, and stays: %w", err), again)
			}
			s.reach("after " + file.Name)
		}
		s.reach("before replacement")
		if err = os.Rename(s.replacement(), s.Path); err != nil {
			return err
		}
		s.reach("after replacement")
		if err = errors.Join(keepFolder(filepath.Dir(s.Path)), keepFolder(s.beside(in.Quarantine))); err != nil {
			return err
		}
		if _, _, placed, err = s.survey(in); err != nil {
			return err
		} else if !placed {
			return ErrStrange
		}
	}
	return s.endIntent()
}

var errPutBack = errors.New("the replacement is gone, so the old database was put back whole")

// putBack moves the old files home and ends the intent.
func (s *Store) putBack(in intent, old []where) error {
	for i, file := range in.Old {
		if old[i].away {
			if err := os.Rename(filepath.Join(s.beside(in.Quarantine), file.Name), s.beside(file.Name)); err != nil {
				return err
			}
			s.reach("put back " + file.Name)
		}
	}
	return s.endIntent()
}

func (s *Store) endIntent() error {
	if err := os.Remove(s.intentPath()); err != nil {
		return err
	}
	return keepFolder(filepath.Dir(s.Path))
}

// recover ends a restore that was interrupted. The caller has the exclusive lock.
func (s *Store) recover(report *Report) error {
	raw, err := os.ReadFile(s.intentPath())
	if errors.Is(err, os.ErrNotExist) {
		return nil // another sync ended it while this one waited
	} else if err != nil {
		return err
	}
	var in intent
	if err = json.Unmarshal(raw, &in); err != nil || in.Version != intentVersion || !in.sound() {
		return errors.Join(fmt.Errorf("%s cannot be used: nothing was touched", s.intentPath()), err)
	}
	switch err = s.replace(in); {
	case errors.Is(err, errPutBack):
		report.Recovered = errPutBack.Error()
		return nil
	case err != nil:
		return err
	}
	report.Recovered = "an interrupted restore was finished"
	return nil
}

// sound refuses names that lead away from the database's folder.
func (in intent) sound() bool {
	if len(in.Old) == 0 || !filepath.IsLocal(in.Quarantine) || in.Replacement.SHA == "" {
		return false
	}
	for _, file := range in.Old {
		if file.Name == "" || filepath.Base(file.Name) != file.Name || !filepath.IsLocal(file.Name) {
			return false
		}
	}
	return true
}

func look(path string) (kept, error) {
	f, err := os.Open(path)
	if err != nil {
		return kept{}, err
	}
	defer f.Close()
	sum := sha256.New()
	n, err := io.Copy(sum, f)
	return kept{filepath.Base(path), n, hex.EncodeToString(sum.Sum(nil))}, err
}

func copyFile(from, to string) error {
	in, err := os.Open(from)
	if err != nil {
		return err
	}
	defer in.Close()
	out, err := os.OpenFile(to, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	_, err = io.Copy(out, in)
	return errors.Join(err, out.Close())
}
