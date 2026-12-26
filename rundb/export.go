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
			err = errors.Join(err, os.RemoveAll(folder)) // this made it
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
	m.SHA256, m.Missing = hex.EncodeToString(sum.Sum(nil)), append([]string{}, missing()...)
	raw, err := withoutPaths(m, "")
	if err != nil {
		return m, err
	}
	return m, os.WriteFile(filepath.Join(folder, ExportManifest), append(raw, '\n'), 0o600)
}

// portable is a record as a line without absolute paths. The name of a
// repository is no path and stays; older records have the folder there.
func portable(r Record) ([]byte, error) {
	if err := r.Check(); err != nil {
		return nil, err
	}
	folder := r.Repo
	if HidePaths(folder) == folder {
		folder = ""
	}
	raw, err := withoutPaths(r, folder)
	return append(raw, '\n'), err
}

func withoutPaths(v any, known string) ([]byte, error) {
	raw, err := json.Marshal(v)
	if err != nil {
		return nil, err
	}
	var all map[string]any
	read := json.NewDecoder(bytes.NewReader(raw))
	read.UseNumber()
	if err := read.Decode(&all); err != nil {
		return nil, err
	}
	return json.Marshal(hidden(all, known))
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
		clean := make(map[string]any, len(v))
		for k := range v {
			clean[HidePaths(k, known)] = hidden(v[k], known)
		}
		return clean
	}
	return v
}

// part is a character of a name in a path. In a path a space is taken in when a
// slash comes a few words later.
const part = `[^\s"'` + "`" + `<>|?,;:()\[\]{}\\/\x1b]`

var (
	drivePath = lazy(`(?i)(?:[a-z]:\\|(?:\b|-[a-z])[a-z]:/|\\\\` + part + `+\\)(?:` + part + `|[\\/]|(?: ` + part + `+){1,4}[\\/])*`)
	rootPath  = lazy(`(^|-[A-Za-z]|file://|\x1b\[[0-9;]*m|[^\w.~/%*-])(//?` + part + `+(?:(?: ` + part + `+){0,4}/` + part + `*)*)`)
)

// HidePaths replaces the absolute paths in a text by references that say nothing
// but are the same for the same path. known are paths to look for as they are.
// Any word after a slash that stands alone counts as a path, such as /c. Where
// the last part of a path has a space in it, what follows the space stays.
func HidePaths(text string, known ...string) string {
	for _, path := range known {
		if path != "" {
			for _, form := range []string{path, strings.ReplaceAll(path, `\`, "/"), strings.ReplaceAll(path, "/", `\`)} {
				text = strings.ReplaceAll(text, form, pathRef(path))
			}
		}
	}
	text = drivePath().ReplaceAllStringFunc(text, func(found string) string {
		if found[0] == '-' { // a flag with its path, -LC:/x
			return found[:2] + pathRef(found[2:])
		}
		return pathRef(found)
	})
	return rootPath().ReplaceAllStringFunc(text, func(found string) string {
		in := rootPath().FindStringSubmatch(found)
		if in[1] == ":" && strings.HasPrefix(in[2], "//") {
			return found // the address of a web page
		}
		return in[1] + pathRef(in[2])
	})
}

// pathRef is a digest of a path, whichever way its slashes go.
func pathRef(path string) string {
	return "path-" + Digest(strings.TrimRight(strings.ReplaceAll(path, `\`, "/"), "/."))[:16]
}
