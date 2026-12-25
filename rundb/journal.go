package rundb

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"
)

// RecordLimit is the longest record a journal takes, its line ends included.
const RecordLimit = 8 << 10

// ErrTooLong says that a record does not fit in RecordLimit.
var ErrTooLong = errors.New("the record is longer than a journal takes")

// Journal is a folder of append-only files, one folder for each day (UTC) and
// one file for each session.
type Journal struct{ Dir string }

var plainSession = lazy(`^[A-Za-z0-9][A-Za-z0-9_-]{0,79}$`)
var deviceName = lazy(`(?i)^(?:con|prn|aux|nul|com\d|lpt\d)$`)

// File is the journal file of a session on the day of a time. A run writes its
// start and its end to one file, so the caller asks once. A session whose id
// cannot be a file name gets a digest of it; no session at all is "cli".
func (j Journal) File(session string, at time.Time) string {
	name := session
	switch {
	case session == "":
		name = "cli"
	case !plainSession().MatchString(session) || deviceName().MatchString(session) || strings.EqualFold(session, "cli"):
		name = "x" + Digest(session)[:32]
	}
	return filepath.Join(j.Dir, at.UTC().Format("2006-01-02"), name+".ndjson")
}

// Append adds a record to a journal file with one write. It takes no lock,
// tries once and does not wait for the disk. The record stands between two line
// ends, so a torn record before it cannot take it along.
func Append(file string, r Record) error {
	raw, err := Encode(r)
	if err != nil {
		return err
	}
	f, err := os.OpenFile(file, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o600)
	if errors.Is(err, os.ErrNotExist) {
		if err = os.MkdirAll(filepath.Dir(file), 0o700); err == nil {
			f, err = os.OpenFile(file, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o600)
		}
	}
	if err != nil {
		return err
	}
	_, err = f.Write(raw)
	return errors.Join(err, f.Close())
}

// Encode gives the bytes that Append writes.
func Encode(r Record) ([]byte, error) {
	if err := r.Check(); err != nil {
		return nil, err
	}
	line, err := json.Marshal(r)
	if err != nil {
		return nil, err
	}
	if len(line)+2 > RecordLimit {
		return nil, ErrTooLong
	}
	raw := make([]byte, 0, len(line)+2)
	raw = append(raw, '\n')
	raw = append(raw, line...)
	return append(raw, '\n'), nil
}

// JournalFile is one file of a journal. Path is relative to the journal, with
// "/" separators, and stays the same on every read.
type JournalFile struct {
	Path string
	Day  string
	Size int64
	At   time.Time
}

var dayFolder = lazy(`^\d{4}-\d\d-\d\d$`)

// Files lists the journal's files, oldest day first. Links are not followed.
func (j Journal) Files() ([]JournalFile, error) {
	days, err := os.ReadDir(j.Dir)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	} else if err != nil {
		return nil, err
	}
	var out []JournalFile
	for _, day := range days {
		if !day.IsDir() || !dayFolder().MatchString(day.Name()) {
			continue
		}
		entries, err := os.ReadDir(filepath.Join(j.Dir, day.Name()))
		if err != nil {
			return out, err
		}
		for _, e := range entries {
			if !e.Type().IsRegular() || !strings.HasSuffix(e.Name(), ".ndjson") {
				continue
			}
			// Windows tells a file's older size in a folder's list until the file is asked itself.
			info, err := os.Lstat(filepath.Join(j.Dir, day.Name(), e.Name()))
			if err != nil {
				continue // it went while this looked
			}
			out = append(out, JournalFile{Path: day.Name() + "/" + e.Name(), Day: day.Name(), Size: info.Size(), At: info.ModTime()})
		}
	}
	return out, nil
}

// Open opens one of the journal's files for reading.
func (j Journal) Open(f JournalFile) (*os.File, error) {
	return os.Open(filepath.Join(j.Dir, filepath.FromSlash(f.Path)))
}

// Decode reads one line of a journal. A field it does not know is no fault.
func Decode(line []byte) (Record, error) {
	var r Record
	if err := json.Unmarshal(bytes.TrimSpace(line), &r); err != nil {
		return Record{}, fmt.Errorf("the line is no record: %w", err)
	}
	return r, r.Check()
}
