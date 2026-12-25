// Package storetest is the one suite that every product runs against its own
// analytics database (A8 of GATE-LEGION-TELEMETRY-SPEC.md).
package storetest

import (
	"bytes"
	"context"
	"crypto/sha256"
	"database/sql"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/rundb/store"
)

// Subject is a product's database in a folder of its own.
type Subject struct {
	// New gives the store. Its database and its sources are inside the folder.
	New func(folder string) *store.Store
	// Feed writes an input into the product's sources. Write does it for a
	// journal. The free text of a failure is Secrets, which the product redacts.
	Feed func(t *testing.T, folder string, what Input)
	// Facts counts what the product's tables say.
	Facts func(ctx context.Context, db *sql.DB) (Facts, error)
	// Dump writes down everything the product's tables say, always in one order,
	// without the times at which something was read.
	Dump func(ctx context.Context, db *sql.DB) (string, error)
	// Export gives what the product exports; nil while it exports nothing.
	Export func(ctx context.Context, db *sql.DB) (string, error)
}

// Run runs the suite.
func Run(t *testing.T, s Subject) {
	runFacts(t, s)
	for name, test := range map[string]func(*testing.T, Subject){
		"the same input twice":         twice,
		"no secret is stored":          secrets,
		"a damaged database":           damaged,
		"damage without a snapshot":    noSnapshot,
		"a database that is gone":      gone,
		"a snapshot that is damaged":   badSnapshot,
		"a locked database":            locked,
		"a full database":              full,
		"a read-only database":         readOnly,
		"a newer database":             newer,
		"a database in use":            inUse,
		"a query writes nothing":       query,
		"an error of a source remains": sourceError,
	} {
		t.Run(name, func(t *testing.T) { test(t, s) })
	}
}

type subject struct {
	Subject
	*store.Store
	t      *testing.T
	folder string
	clock  time.Time
}

func begin(t *testing.T, s Subject) *subject {
	folder := t.TempDir()
	at := &subject{Subject: s, Store: s.New(folder), t: t, folder: folder, clock: time.Now()}
	at.Store.Now = func() time.Time { return at.clock }
	return at
}

func (s *subject) feed(what Input) { s.t.Helper(); s.Feed(s.t, s.folder, what) }

// sync gives what the tables say after a sync, which must be good.
func (s *subject) sync() (string, store.Report) {
	s.t.Helper()
	session, report, err := s.Sync(context.Background())
	if err != nil {
		s.t.Fatal(err)
	}
	if report.SnapshotProblem != nil {
		s.t.Fatal(report.SnapshotProblem)
	}
	return s.dump(session), report
}

func (s *subject) dump(session *store.Session) string {
	s.t.Helper()
	text, err := s.Dump(context.Background(), session.DB)
	if err = errors.Join(err, session.Close()); err != nil {
		s.t.Fatal(err)
	}
	if text == "" {
		s.t.Fatal("the tables are empty")
	}
	return text
}

func (s *subject) read() (string, bool) {
	s.t.Helper()
	session, err := s.Read(context.Background())
	if err != nil {
		s.t.Fatal(err)
	}
	return s.dump(session), session.Snapshot
}

// fails is a sync that must fail in this way.
func (s *subject) fails(want store.Kind) error {
	s.t.Helper()
	session, _, err := s.Sync(context.Background())
	if err == nil {
		session.Close()
		s.t.Fatalf("the sync did not fail; it should be %s", want)
	}
	if got := store.KindOf(err); got != want {
		s.t.Fatalf("it is called %s, not %s: %v", got, want, err)
	}
	return err
}

// Files gives every file under a folder with a digest of what it holds.
func Files(t *testing.T, folder string) map[string]string {
	t.Helper()
	all, err := Digests(folder)
	if err != nil {
		t.Fatal(err)
	}
	return all
}

// Digests is Files for a process that is not the test itself. While SQLite
// writes, Windows lets nobody read the locked bytes of a -shm file; then its
// size stands for it.
func Digests(folder string) (map[string]string, error) {
	all := map[string]string{}
	err := filepath.WalkDir(folder, func(path string, e os.DirEntry, err error) error {
		if err != nil || e.IsDir() {
			return err
		}
		raw, err := os.ReadFile(path)
		if err != nil && strings.HasSuffix(path, "-shm") {
			info, err := e.Info()
			if err == nil {
				all[path] = fmt.Sprint("locked, ", info.Size())
			}
			return err
		}
		sum := sha256.Sum256(raw)
		all[path] = hex.EncodeToString(sum[:])
		return err
	})
	return all, err
}

// Same fails when a file was made, changed or removed.
func Same(t *testing.T, before, after map[string]string) {
	t.Helper()
	for path, sum := range after {
		if was, known := before[path]; !known {
			t.Errorf("%s was made", path)
		} else if was != sum {
			t.Errorf("%s was changed", path)
		}
	}
	for path := range before {
		if _, there := after[path]; !there {
			t.Errorf("%s was removed", path)
		}
	}
}

// Damage writes over the middle of a file, or over its beginning.
func Damage(t *testing.T, path string, beginning bool) {
	t.Helper()
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	from, to := 4096, len(raw)
	if beginning {
		from, to = 0, 4096
	}
	if to <= from {
		t.Fatalf("%s is too small to damage", path)
	}
	copy(raw[from:to], bytes.Repeat([]byte{0xA5}, to-from))
	if err := os.WriteFile(path, raw, 0o600); err != nil {
		t.Fatal(err)
	}
}

func twice(t *testing.T, sub Subject) {
	s := begin(t, sub)
	s.feed(Failure)
	first, _ := s.sync()
	if again, _ := s.sync(); again != first {
		t.Fatalf("the second read changed the tables\n%s\n---\n%s", first, again)
	}
	s.feed(Pass)
	both, _ := s.sync()
	if both == first {
		t.Fatal("the second part told nothing")
	}
	once := begin(t, sub)
	once.feed(Failure)
	once.feed(Pass)
	if atOnce, _ := once.sync(); atOnce != both {
		t.Fatalf("read in two parts it says\n%s\n--- and at once\n%s", both, atOnce)
	}
}

func secrets(t *testing.T, sub Subject) {
	s := begin(t, sub)
	s.feed(Failure)
	s.feed(Pass)
	session, _, err := s.Sync(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer session.Close()
	if s.Export != nil {
		if text, err := s.Export(context.Background(), session.DB); err != nil || strings.Contains(text, secret) {
			t.Errorf("a secret is in the export, or: %v", err)
		}
	}
	base := strings.TrimSuffix(s.Path, filepath.Ext(s.Path))
	for path := range Files(t, s.folder) { // the -wal too, while it is full
		if !strings.HasPrefix(path, base+".") || strings.HasSuffix(path, ".lock") || strings.HasSuffix(path, "-shm") {
			continue
		}
		if raw, err := os.ReadFile(path); err != nil {
			t.Fatal(err)
		} else if bytes.Contains(raw, []byte(secret)) {
			t.Errorf("a secret is in %s", path)
		}
	}
}

func damaged(t *testing.T, sub Subject) {
	s := begin(t, sub)
	s.feed(Failure)
	if _, report := s.sync(); !report.SnapshotMade {
		t.Fatal("the first sync made no snapshot")
	}
	s.feed(Pass)
	want, report := s.sync()
	if report.SnapshotMade {
		t.Fatal("a second snapshot was made on the same day")
	}
	for round, beginning := range []bool{true, false, true} {
		Damage(t, s.Path, beginning)
		harmed := Files(t, filepath.Dir(s.Path))[s.Path]
		s.clock = s.clock.Add(time.Minute)
		got, report := s.sync()
		if report.Restored == nil || report.Restored.Empty() {
			t.Fatalf("round %d: %+v", round, report)
		}
		if got != want {
			t.Fatalf("round %d: it says\n%s\n--- and said\n%s", round, got, want)
		}
		if moved := Files(t, report.Restored.Quarantine)[filepath.Join(report.Restored.Quarantine, filepath.Base(s.Path))]; moved != harmed {
			t.Fatalf("round %d: the damaged file was not kept as it was", round)
		}
		if live, snapshot := s.read(); live != want || snapshot {
			t.Fatalf("round %d: a query gets another answer", round)
		}
	}
	if again, report := s.sync(); again != want || report.Restored != nil {
		t.Fatal("a good database was replaced")
	}
}

func noSnapshot(t *testing.T, sub Subject) {
	s := begin(t, sub)
	s.feed(Failure)
	want, _ := s.sync()
	if err := os.RemoveAll(s.SnapshotDir()); err != nil {
		t.Fatal(err)
	}
	Damage(t, s.Path, true)
	got, report := s.sync()
	if report.Restored == nil || !report.Restored.Empty() || got != want {
		t.Fatalf("%+v\n%s", report, got)
	}
}

func gone(t *testing.T, sub Subject) {
	for _, empty := range []bool{false, true} {
		s := begin(t, sub)
		s.feed(Failure)
		first, _ := s.sync()
		s.feed(Pass)
		want, _ := s.sync()
		if empty { // the files beside it stay
			if err := os.Truncate(s.Path, 0); err != nil {
				t.Fatal(err)
			}
		} else {
			for _, side := range []string{"", "-wal", "-shm"} {
				if err := os.Remove(s.Path + side); err != nil {
					t.Fatal(err)
				}
			}
		}
		before := Files(t, s.folder)
		if got, snapshot := s.read(); got != first || !snapshot {
			t.Fatal("the snapshot does not answer")
		}
		Same(t, before, Files(t, s.folder))
		if got, report := s.sync(); report.Restored == nil || report.Restored.Empty() || got != want {
			t.Fatalf("a new database hides what the snapshots hold: %+v\n%s", report.Restored, got)
		}
	}
}

func badSnapshot(t *testing.T, sub Subject) {
	s := begin(t, sub)
	s.feed(Failure)
	s.sync()
	s.clock = s.clock.Add(25 * time.Hour)
	s.feed(Pass)
	want, report := s.sync()
	if !report.SnapshotMade {
		t.Fatal("no snapshot after a day")
	}
	older, two, err := s.OldestSnapshot()
	if err != nil || !two {
		t.Fatal(err)
	}
	all, err := filepath.Glob(filepath.Join(s.SnapshotDir(), "*.db"))
	if err != nil || len(all) != 2 {
		t.Fatal(all, err)
	}
	Damage(t, all[1], true) // the names begin with the time
	for _, how := range []string{"damaged", "empty"} {
		if how == "empty" {
			if err := os.Truncate(all[1], 0); err != nil {
				t.Fatal(err)
			}
		}
		Damage(t, s.Path, true)
		got, report := s.sync()
		if report.Restored == nil || len(report.Restored.Rejected) != 1 || !report.Restored.SnapshotAt.Equal(older) || got != want {
			t.Fatalf("the newest snapshot is %s: %+v\n%s", how, report.Restored, got)
		}
	}
}

func locked(t *testing.T, sub Subject) {
	s := begin(t, sub)
	s.feed(Failure)
	want, _ := s.sync()
	other, err := sql.Open("sqlite", s.Path)
	if err != nil {
		t.Fatal(err)
	}
	defer other.Close()
	other.SetMaxOpenConns(1)
	if _, err := other.Exec("begin immediate"); err != nil {
		t.Fatal(err)
	}
	s.feed(Pass)
	s.fails(store.Busy)
	if _, err := other.Exec("rollback"); err != nil {
		t.Fatal(err)
	}
	if got, report := s.sync(); got == want || report.Restored != nil {
		t.Fatal("the sync after the lock did not go on")
	}
}

func full(t *testing.T, sub Subject) {
	s := begin(t, sub)
	s.feed(Failure)
	want, _ := s.sync()
	fill := s.Fill
	s.Fill = func(ctx context.Context, db *sql.DB) error {
		if _, err := db.ExecContext(ctx, "pragma max_page_count = 1"); err != nil { // SQLite takes the size it has
			return err
		}
		if _, err := db.ExecContext(ctx, "create table filler as with recursive n(i) as (select 1 union all select i + 1 from n where i < 1000) select randomblob(1000) from n"); err != nil {
			return err
		}
		return fill(ctx, db)
	}
	s.feed(Pass)
	s.fails(store.Full)
	if got, _ := s.read(); got != want {
		t.Fatal("what was read before did not stay")
	}
	s.Fill = fill
	if _, report := s.sync(); report.Restored != nil {
		t.Fatal("a full disk was taken for damage")
	}
}

func readOnly(t *testing.T, sub Subject) {
	if os.Geteuid() == 0 {
		t.Skip("root may write every file")
	}
	s := begin(t, sub)
	s.feed(Failure)
	want, _ := s.sync()
	if err := os.Chmod(s.Path, 0o400); err != nil {
		t.Fatal(err)
	}
	defer os.Chmod(s.Path, 0o600)
	s.fails(store.ReadOnly)
	if got, _ := s.read(); got != want {
		t.Fatal("it cannot be read")
	}
}

func newer(t *testing.T, sub Subject) {
	s := begin(t, sub)
	s.feed(Failure)
	s.sync()
	s.Version++
	schema := s.Schema
	s.Schema = "create table later (x)"
	for _, old := range []string{s.Path, s.Path + "-wal", s.Path + "-shm", s.SnapshotDir()} {
		if err := os.RemoveAll(old); err != nil {
			t.Fatal(err)
		}
	}
	fill := s.Fill
	s.Fill = func(context.Context, *sql.DB) error { return nil }
	session, _, err := s.Sync(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	s.Version, s.Schema, s.Fill = s.Version-1, schema, fill
	s.fails(store.Newer) // the version is only in the -wal yet
	if err := session.Close(); err != nil {
		t.Fatal(err)
	}
	before := Files(t, s.folder)
	s.fails(store.Newer)
	if _, err := s.Read(context.Background()); !errors.Is(err, store.ErrNewer) {
		t.Fatal(err)
	}
	Same(t, before, Files(t, s.folder))
}

func inUse(t *testing.T, sub Subject) {
	s := begin(t, sub)
	s.feed(Failure)
	want, _ := s.sync()
	reader, err := s.Read(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	Damage(t, s.Path, true)
	before := Files(t, s.folder)[s.Path]
	if _, _, err := s.Sync(context.Background()); !errors.Is(err, store.ErrInUse) {
		t.Fatal(err)
	}
	if Files(t, s.folder)[s.Path] != before {
		t.Fatal("a database in use was changed")
	}
	if err := reader.Close(); err != nil {
		t.Fatal(err)
	}
	if got, report := s.sync(); report.Restored == nil || got != want {
		t.Fatal("it was not restored once it was free")
	}
}

func query(t *testing.T, sub Subject) {
	s := begin(t, sub)
	if _, err := s.Read(context.Background()); !errors.Is(err, store.ErrNone) {
		t.Fatal(err)
	}
	s.feed(Failure)
	before := Files(t, s.folder)
	if _, err := s.Read(context.Background()); !errors.Is(err, store.ErrNone) {
		t.Fatal(err)
	}
	Same(t, before, Files(t, s.folder))
	first, _ := s.sync()
	s.feed(Pass)
	want, _ := s.sync()

	before = Files(t, s.folder)
	if got, snapshot := s.read(); got != want || snapshot {
		t.Fatal("the database that the sync closed does not answer")
	}
	Same(t, before, Files(t, s.folder))

	for _, side := range []string{"-wal", "-shm"} {
		if err := os.Remove(s.Path + side); err != nil {
			t.Fatal(err)
		}
		before = Files(t, s.folder)
		if got, snapshot := s.read(); got != first || !snapshot {
			t.Fatalf("without %s the snapshot does not answer", side)
		}
		Same(t, before, Files(t, s.folder))
		if got, report := s.sync(); got != want || report.Restored != nil {
			t.Fatalf("a sync without %s", side)
		}
	}
}

func sourceError(t *testing.T, sub Subject) {
	s := begin(t, sub)
	s.feed(Failure)
	want, _ := s.sync()
	fill := s.Fill
	s.Fill = func(context.Context, *sql.DB) error { return errors.New("another file: file is not a database") }
	if _, _, err := s.Sync(context.Background()); err == nil {
		t.Fatal("the sync did not fail")
	}
	s.Fill = fill
	if exists, _ := filepath.Glob(filepath.Join(s.QuarantineDir(), "*")); len(exists) != 0 {
		t.Fatal("a good database was replaced because a source is damaged")
	}
	if got, _ := s.sync(); got != want {
		t.Fatal(got)
	}
}
