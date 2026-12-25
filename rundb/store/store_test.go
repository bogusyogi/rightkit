package store_test

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/rundb"
	"github.com/bogusyogi/rightkit/rundb/store"
	"github.com/bogusyogi/rightkit/rundb/store/storetest"
)

// sample is the smallest product: it keeps the records of one journal.
func sample(folder string) *store.Store {
	return &store.Store{
		Path:    filepath.Join(folder, "a % # name", "sample.db"),
		Version: 1,
		Schema: `create table event (id text primary key, digest text not null, run text not null, kind text not null,
				at text not null, outcome text not null, name text not null, says text not null, gate text not null,
				pid integer not null, process_start integer not null);
			create table quarantine (id text, digest text, primary key (id, digest));
			create table gone (run text primary key);
			create table cursor (path text primary key, generation integer, at integer, size integer, head text, before text);`,
		Fill: func(ctx context.Context, db *sql.DB) error {
			return fill(ctx, db, rundb.Journal{Dir: filepath.Join(folder, "journal")})
		},
	}
}

func fill(ctx context.Context, db *sql.DB, journal rundb.Journal) error {
	files, err := journal.Files()
	if err != nil {
		return err
	}
	for _, file := range files {
		if err := fillFrom(ctx, db, journal, file); err != nil {
			return err
		}
	}
	rows, err := db.QueryContext(ctx, `select run, pid, process_start from event s where kind = 'storetest.run.started' and pid > 0
		and not exists (select 1 from event e where e.run = s.run and e.kind = 'storetest.run.finished')`)
	if err != nil {
		return err
	}
	var dead []string
	for rows.Next() {
		var run string
		var pid int
		var start int64
		if err := rows.Scan(&run, &pid, &start); err != nil {
			return errors.Join(err, rows.Close())
		}
		if rundb.StateOf(pid, start) == rundb.ProcessGone {
			dead = append(dead, run)
		}
	}
	if err := errors.Join(rows.Err(), rows.Close()); err != nil {
		return err
	}
	for _, run := range dead {
		if _, err := db.ExecContext(ctx, "insert or ignore into gone values (?)", run); err != nil {
			return err
		}
	}
	return nil
}

func fillFrom(ctx context.Context, db *sql.DB, journal rundb.Journal, file rundb.JournalFile) error {
	f, err := journal.Open(file)
	if err != nil {
		return err
	}
	defer f.Close()
	tx, err := db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	var c rundb.Cursor
	err = tx.QueryRow("select generation, at, size, head, before from cursor where path = ?", file.Path).Scan(&c.Generation, &c.At, &c.Size, &c.Head, &c.Before)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return err
	}
	got, err := rundb.ReadTail(f, c)
	if err != nil {
		return err
	}
	for _, line := range got.Lines {
		r, err := rundb.Decode(line.Text)
		if err != nil {
			continue // a torn record
		}
		var data struct {
			storetest.Begun
			Says string `json:"says"`
		}
		if err := json.Unmarshal(r.Data, &data); err != nil {
			return err
		}
		digest := rundb.Digest(string(line.Text))
		var known string
		switch err := tx.QueryRow("select digest from event where id = ?", r.EventID).Scan(&known); {
		case errors.Is(err, sql.ErrNoRows):
			_, err = tx.Exec("insert into event values (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", r.EventID, digest, r.RunID, r.Kind,
				r.At, r.Outcome, data.Name, rundb.Excerpt(data.Says), r.GateRunID, data.PID, data.Start)
			if err != nil {
				return err
			}
		case err != nil:
			return err
		case known != digest:
			if _, err := tx.Exec("insert or ignore into quarantine values (?, ?)", r.EventID, digest); err != nil {
				return err
			}
		}
	}
	c = got.Cursor
	if _, err := tx.Exec("replace into cursor values (?, ?, ?, ?, ?, ?)", file.Path, c.Generation, c.At, c.Size, c.Head, c.Before); err != nil {
		return err
	}
	return tx.Commit()
}

func feed(t *testing.T, folder string, what storetest.Input) {
	t.Helper()
	storetest.Write(t, filepath.Join(folder, "journal", "2026-01-02", "s.ndjson"), what)
}

func facts(ctx context.Context, db *sql.DB) (storetest.Facts, error) {
	var f storetest.Facts
	err := db.QueryRowContext(ctx, `with ended as (select * from event where kind = 'storetest.run.finished'),
			fault as (select name, max(at) as at from ended where outcome = 'fail' group by name)
		select (select count(distinct run) from event),
			(select count(*) from ended where outcome = 'pass'),
			(select count(*) from ended where outcome = 'fail'),
			(select count(*) from gone where run not in (select run from ended)),
			(select count(distinct run) from event where run not in (select run from ended) and run not in (select run from gone)),
			(select count(*) from fault f where not exists (select 1 from ended e where e.name = f.name and e.outcome = 'pass' and e.at > f.at)),
			(select count(*) from fault f where exists (select 1 from ended e where e.name = f.name and e.outcome = 'pass' and e.at > f.at)),
			(select count(*) from quarantine),
			(select count(distinct run) from event where gate <> '')`).
		Scan(&f.Runs, &f.Passed, &f.Failed, &f.Interrupted, &f.Open, &f.OpenProblems, &f.Recovered, &f.Quarantined, &f.Linked)
	return f, err
}

func dump(ctx context.Context, db *sql.DB) (string, error) {
	rows, err := db.QueryContext(ctx, `select id || ' ' || run || ' ' || kind || ' ' || at || ' ' || outcome || ' ' || says from event
		union all select 'quarantined ' || id || ' ' || digest from quarantine
		union all select 'gone ' || run from gone order by 1`)
	if err != nil {
		return "", err
	}
	defer rows.Close()
	var out strings.Builder
	for rows.Next() {
		var line string
		if err := rows.Scan(&line); err != nil {
			return "", err
		}
		fmt.Fprintln(&out, line)
	}
	return out.String(), rows.Err()
}

func TestSuite(t *testing.T) {
	storetest.Run(t, storetest.Subject{New: sample, Feed: feed, Facts: facts, Dump: dump, Export: dump})
}

func TestAnOlderDatabaseAndItsSnapshotAreUpgraded(t *testing.T) {
	folder := t.TempDir()
	s := sample(folder)
	feed(t, folder, storetest.Failure)
	want, _ := syncText(t, s)
	s.Version = 2
	if _, _, err := s.Sync(context.Background()); err == nil || store.KindOf(err) == store.Damaged {
		t.Fatalf("older tables were used as they are: %v", err)
	}
	upgrades := 0
	s.Upgrade = func(ctx context.Context, tx *sql.Tx, from int) error {
		upgrades++
		_, err := tx.ExecContext(ctx, "alter table gone add column since text")
		return err
	}
	if got, _ := syncText(t, s); got != want || upgrades != 1 {
		t.Fatal(upgrades, got)
	}
	storetest.Damage(t, s.Path, true)
	got, report := syncText(t, s)
	if report.Restored == nil || report.Restored.Empty() || got != want || upgrades != 2 {
		t.Fatalf("%d %+v\n%s", upgrades, report.Restored, got)
	}
}

// The test program is also the process that dies in the middle of a restore,
// and the one that reads while another writes.
func TestMain(m *testing.M) {
	folder := os.Getenv("STORE_FOLDER")
	switch os.Getenv("STORE_CHILD") {
	case "":
		os.Exit(m.Run())
	case "restore":
		at, _ := strconv.Atoi(os.Getenv("STORE_DIES_AT"))
		s := sample(folder)
		seen := 0
		s.StopAt(func(place string) {
			if seen++; seen == at {
				fmt.Print(place)
				os.Exit(3)
			}
		})
		session, _, err := s.Sync(context.Background())
		if err != nil {
			fmt.Print(err)
			os.Exit(1)
		}
		session.Close()
	case "read":
		session, err := sample(folder).Read(context.Background())
		if err != nil {
			fmt.Print(err)
			os.Exit(1)
		}
		text, err := dump(context.Background(), session.DB)
		if err = errors.Join(err, session.Close()); err != nil || session.Snapshot {
			fmt.Print("snapshot ", session.Snapshot, err)
			os.Exit(1)
		}
		fmt.Print(text)
	case "files":
		all, err := storetest.Digests(folder)
		if err != nil {
			fmt.Print(err)
			os.Exit(1)
		}
		fmt.Print(all) // in the order of its keys
	}
	os.Exit(0)
}

func child(t *testing.T, job, folder string, env ...string) (string, int) {
	t.Helper()
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	c := exec.Command(exe)
	c.Env = append(append(os.Environ(), "STORE_CHILD="+job, "STORE_FOLDER="+folder), env...)
	out, err := c.Output()
	var exit *exec.ExitError
	if err != nil && !errors.As(err, &exit) {
		t.Fatal(err)
	}
	return string(out), c.ProcessState.ExitCode()
}

func syncText(t *testing.T, s *store.Store) (string, store.Report) {
	t.Helper()
	session, report, err := s.Sync(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	text, err := dump(context.Background(), session.DB)
	if err = errors.Join(err, session.Close()); err != nil {
		t.Fatal(err)
	}
	return text, report
}

// broken gives a folder with a damaged database, and what it said before.
func broken(t *testing.T) (string, *store.Store, string) {
	t.Helper()
	folder := t.TempDir()
	s := sample(folder)
	feed(t, folder, storetest.Failure)
	syncText(t, s)
	feed(t, folder, storetest.Pass)
	want, _ := syncText(t, s)
	storetest.Damage(t, s.Path, true)
	return folder, s, want
}

func intentOf(s *store.Store) string { return strings.TrimSuffix(s.Path, ".db") + ".intent.json" }

func TestARestoreThatDiesAnywhereEndsWhole(t *testing.T) {
	places := 0
	for at := 1; ; at++ {
		folder, s, want := broken(t)
		harmed := storetest.Files(t, folder)[s.Path]
		place, code := child(t, "restore", folder, "STORE_DIES_AT="+strconv.Itoa(at))
		if code == 0 {
			break
		}
		if code != 3 {
			t.Fatal(place)
		}
		places++
		t.Run(place, func(t *testing.T) {
			if _, err := os.Stat(intentOf(s)); err == nil {
				before := storetest.Files(t, folder)
				if _, err := s.Read(context.Background()); !errors.Is(err, store.ErrMaintenance) {
					t.Fatalf("a query in the middle of a restore: %v", err)
				}
				storetest.Same(t, before, storetest.Files(t, folder))
			}
			if got, _ := syncText(t, s); got != want {
				t.Fatalf("it says\n%s\n--- and said\n%s", got, want)
			}
			if _, err := os.Stat(intentOf(s)); err == nil {
				t.Fatal("the intent is still there")
			}
			sets, _ := filepath.Glob(filepath.Join(s.QuarantineDir(), "*", "sample.db"))
			if len(sets) != 1 || storetest.Files(t, filepath.Dir(sets[0]))[sets[0]] != harmed {
				t.Fatal("the damaged file is not kept as it was", sets)
			}
		})
	}
	if places < 8 { // built, intent, before and after each of three files, before and after the replacement
		t.Fatalf("it died in only %d places", places)
	}
}

// halfMoved is a restore that died when only the database itself was moved away.
func halfMoved(t *testing.T) (string, *store.Store, string) {
	t.Helper()
	folder, s, want := broken(t)
	if place, _ := child(t, "restore", folder, "STORE_DIES_AT=4"); place != "after sample.db" {
		t.Fatalf("it died at %q", place)
	}
	return folder, s, want
}

func TestALostReplacementPutsTheOldFilesBack(t *testing.T) {
	_, s, want := halfMoved(t)
	if err := os.Remove(strings.TrimSuffix(s.Path, ".db") + ".restored"); err != nil {
		t.Fatal(err)
	}
	got, report := syncText(t, s) // put back, found damaged, restored again
	if report.Recovered == "" || report.Restored == nil || got != want {
		t.Fatalf("%+v\n%s", report, got)
	}
}

func TestAStrangeFileStopsEverything(t *testing.T) {
	for _, name := range []string{"sample.db", "sample.restored", "sample.db-journal"} {
		t.Run(name, func(t *testing.T) {
			folder, s, _ := halfMoved(t)
			if err := os.WriteFile(filepath.Join(filepath.Dir(s.Path), name), []byte("something else"), 0o600); err != nil {
				t.Fatal(err)
			}
			before := storetest.Files(t, folder)
			if _, _, err := s.Sync(context.Background()); !errors.Is(err, store.ErrStrange) {
				t.Fatal(err)
			}
			storetest.Same(t, before, storetest.Files(t, folder))
		})
	}
}

// SQLite does not see a journal whose database is gone, so it is still there.
func TestAJournalWithoutItsDatabaseIsMovedAway(t *testing.T) {
	_, s, want := broken(t)
	for _, side := range []string{"", "-wal", "-shm"} {
		if err := os.Remove(s.Path + side); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(s.Path+"-journal", []byte("left over"), 0o600); err != nil {
		t.Fatal(err)
	}
	got, report := syncText(t, s)
	if report.Restored == nil || got != want {
		t.Fatalf("%+v\n%s", report, got)
	}
	if raw, err := os.ReadFile(filepath.Join(report.Restored.Quarantine, "sample.db-journal")); err != nil || string(raw) != "left over" {
		t.Fatalf("%q %v", raw, err)
	}
	syncText(t, s)
}

// The index of the -wal file is never saved, so a power loss can change it.
func TestAChangedIndexDoesNotStopARestore(t *testing.T) {
	for _, at := range []string{"3", "4", "8"} { // before the first move, after it, and with all three moved
		folder, s, want := broken(t)
		place, _ := child(t, "restore", folder, "STORE_DIES_AT="+at)
		found := 0
		sets, _ := filepath.Glob(filepath.Join(s.QuarantineDir(), "*", "sample.db-shm"))
		for _, path := range append(sets, s.Path+"-shm") {
			if _, err := os.Stat(path); err == nil {
				found++
				if err := os.WriteFile(path, []byte("lost"), 0o600); err != nil {
					t.Fatal(err)
				}
			}
		}
		if found != 1 {
			t.Fatalf("%s: %d index files", place, found)
		}
		if got, report := syncText(t, s); got != want || report.Recovered == "" {
			t.Fatalf("%s: %+v\n%s", place, report, got)
		}
	}
}

func TestASnapshotFromTheFutureIsTheLastChoice(t *testing.T) {
	folder := t.TempDir()
	s := sample(folder)
	right := time.Now().UTC().Truncate(time.Second)
	clock := right.AddDate(1, 0, 0)
	s.Now = func() time.Time { return clock }
	feed(t, folder, storetest.Failure)
	syncText(t, s)
	clock = right
	feed(t, folder, storetest.Pass)
	if _, report := syncText(t, s); !report.SnapshotMade {
		t.Fatal("no snapshot once the clock was right")
	}
	if at, two, err := s.OldestSnapshot(); two || err != nil {
		t.Fatalf("a source may be cleaned up to %s, %v", at, err)
	}
	storetest.Damage(t, s.Path, true)
	if _, report := syncText(t, s); report.Restored == nil || !report.Restored.SnapshotAt.Equal(right) {
		t.Fatalf("%+v", report.Restored)
	}
	clock = right.Add(25 * time.Hour)
	syncText(t, s)
	if at, two, err := s.OldestSnapshot(); !two || err != nil || !at.Equal(right) {
		t.Fatal(at, two, err)
	}
	if all, _ := filepath.Glob(filepath.Join(s.SnapshotDir(), "*.db")); len(all) != 2 {
		t.Fatal(all)
	}
}

func TestAnotherProcessReadsWhileOneWrites(t *testing.T) {
	folder := t.TempDir()
	s := sample(folder)
	feed(t, folder, storetest.Failure)
	want, _ := syncText(t, s)
	feed(t, folder, storetest.Pass)
	session, _, err := s.Sync(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	defer session.Close()
	both, err := dump(context.Background(), session.DB)
	if err != nil {
		t.Fatal(err)
	}
	tx, err := session.DB.Begin()
	if err != nil {
		t.Fatal(err)
	}
	if _, err := tx.Exec("delete from event"); err != nil {
		t.Fatal(err)
	}
	// Another process looks: on Unix, one that closes a database's file gives up its own locks on it.
	before, _ := child(t, "files", folder)
	got, code := child(t, "read", folder)
	if code != 0 || got != both || got == want {
		t.Fatal(code, got)
	}
	if after, _ := child(t, "files", folder); after != before {
		t.Fatalf("the query changed a file\n%s\n%s", before, after)
	}
	if err := tx.Rollback(); err != nil {
		t.Fatal(err)
	}
}
