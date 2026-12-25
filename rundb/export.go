package rundb

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"iter"
	"os"
	"path/filepath"
	"strings"
)

// The files of an export.
const (
	ExportRecords  = "records.ndjson"
	ExportManifest = "manifest.json"
)

// Manifest says what an export holds and what is known to be missing from it.
type Manifest struct {
	Rundb           string         `json:"rundb_version"`
	RecordVersion   int            `json:"record_version"`
	Producer        string         `json:"producer"`
	ProducerVersion string         `json:"producer_version"`
	MadeAt          string         `json:"made_at"`
	Scope           map[string]any `json:"scope,omitempty"`
	Records         int            `json:"records"`
	Kinds           map[string]int `json:"kinds"`
	FirstAt         string         `json:"first_at,omitempty"`
	LastAt          string         `json:"last_at,omitempty"`
	Missing         []string       `json:"known_missing"`
	File            string         `json:"file"`
	Bytes           int64          `json:"bytes"`
	SHA256          string         `json:"sha256"`
}

// Export writes records and their manifest into a new folder. Absolute paths are
// replaced (HidePaths). The manifest is written last: a folder without one is no
// export. missing is asked after the last record.
func Export(folder string, m Manifest, records iter.Seq2[Record, error], missing func() []string) (_ Manifest, err error) {
	if err = os.Mkdir(folder, 0o700); err != nil {
		return m, err // it never adds to a folder that is there
	}
	file := filepath.Join(folder, ExportRecords)
	defer func() {
		if err != nil {
			err = errors.Join(err, os.Remove(file), os.Remove(folder))
		}
	}()
	f, err := os.OpenFile(file, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o600)
	if err != nil {
		return m, err
	}
	sum, text := sha256.New(), bufio.NewWriter(f)
	m.Rundb, m.RecordVersion, m.File, m.Kinds = Version, RecordVersion, ExportRecords, map[string]int{}
	write := func() error {
		for r, err := range records {
			if err != nil {
				return err
			}
			line, err := portable(r)
			if err != nil {
				return err
			}
			n, err := io.MultiWriter(sum, text).Write(line)
			if err != nil {
				return err
			}
			m.Records++
			m.Bytes += int64(n)
			m.Kinds[r.Kind]++
			if m.FirstAt == "" || r.At < m.FirstAt {
				m.FirstAt = r.At
			}
			m.LastAt = max(m.LastAt, r.At)
		}
		return text.Flush()
	}
	if err = errors.Join(write(), f.Close()); err != nil {
		return m, err
	}
	m.SHA256, m.Missing = hex.EncodeToString(sum.Sum(nil)), []string{}
	for _, what := range missing() {
		m.Missing = append(m.Missing, HidePaths(what))
	}
	raw, err := json.MarshalIndent(m, "", "  ")
	if err != nil {
		return m, err
	}
	return m, os.WriteFile(filepath.Join(folder, ExportManifest), append(raw, '\n'), 0o600)
}

// portable is a record as a line without absolute paths.
func portable(r Record) ([]byte, error) {
	if err := r.Check(); err != nil {
		return nil, err
	}
	raw, err := json.Marshal(r)
	if err != nil {
		return nil, err
	}
	var all map[string]any
	read := json.NewDecoder(bytes.NewReader(raw))
	read.UseNumber()
	if err := read.Decode(&all); err != nil {
		return nil, err
	}
	if r.Repo != "" {
		all["repo"] = pathRef(r.Repo)
	}
	raw, err = json.Marshal(hidden(all, r.Repo))
	return append(raw, '\n'), err
}

func hidden(v any, known string) any {
	switch v := v.(type) {
	case string:
		return HidePaths(v, known)
	case []any:
		for i := range v {
			v[i] = hidden(v[i], known)
		}
	case map[string]any:
		for k := range v {
			v[k] = hidden(v[k], known)
		}
	}
	return v
}

// In a path a space is taken in when a slash comes a few words later.
var (
	drivePath = lazy(`(?i)(?:\b[a-z]:[\\/]|\\\\[\w.$-]+\\)(?:[^\s"'<>|*?,;:)\]]|(?: [^\s"'<>|*?,;:)\]\\/]+){1,4}[\\/])*`)
	rootPath  = lazy(`(^|[\s"'=(\[:,])(/[\w.@%+~-]+(?:(?: [\w.@%+~-]+){0,4}/[\w.@%+~-]*)+)`)
)

// HidePaths replaces the absolute paths in a text by references that say nothing
// but are the same for the same path. known are paths to look for as they are.
// Where the last part of another one has a space in it, what follows stays.
func HidePaths(text string, known ...string) string {
	for _, path := range known {
		if path != "" {
			for _, form := range []string{path, strings.ReplaceAll(path, `\`, "/"), strings.ReplaceAll(path, "/", `\`)} {
				text = strings.ReplaceAll(text, form, pathRef(path))
			}
		}
	}
	text = drivePath().ReplaceAllStringFunc(text, pathRef)
	return rootPath().ReplaceAllStringFunc(text, func(found string) string {
		at := strings.Index(found, "/")
		return found[:at] + pathRef(found[at:])
	})
}

// pathRef is a digest of a path, whichever way its slashes go.
func pathRef(path string) string {
	return "path-" + Digest(strings.TrimRight(strings.ReplaceAll(path, `\`, "/"), "/."))[:16]
}
