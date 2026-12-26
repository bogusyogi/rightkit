package rundb

import (
	"encoding/json"
	"errors"
	"iter"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestPathsAreHidden(t *testing.T) {
	for text, left := range map[string]string{
		`open D:\work\zebra\a.go:12: no such file`:            "open #:12: no such file",
		`at C:/zebra/b.go, line 3`:                            "at #, line 3",
		`"C:\\Program Files\\Zebra App\\x.exe" failed`:        `"#" failed`,
		`\\zebra\share\x is gone`:                             "# is gone",
		`cd /home/zebra/src && make`:                          "cd # && make",
		`file=/Volumes/My Zebra Disk/a/b`:                     "file=#",
		`/zebra/a:3:5: undefined: x`:                          "#:3:5: undefined: x",
		`see https://example.com/a/b and either/or, 3/4, n/a`: `see https://example.com/a/b and either/or, 3/4, n/a`,
		"--> `/zebra/x/a.rs`:3":                               "--> `#`:3",
		`file:///zebra/x/a.rs`:                                `file://#`,
		`cc -L/zebra/x/lib`:                                   `cc -L#`,
		`cc -LC:/zebra/l`:                                     `cc -L#`,
		`cc -L/zebra/lib -I/zebra/i`:                          `cc -L#`, // as if "lib -I" were a folder; too much is better than too little
		`a;/zebra/a|/zebra/b {/zebra/c}`:                      `a;#|# {#}`,
		"\x1b[31m/zebra/x/a.go\x1b[0m bad":                    "\x1b[31m#\x1b[0m bad",
		`from //zebra/share/x`:                                `from #`,
		`in /zebra`:                                           `in #`,
		`/Users/***/zebra/a.rs and C:\Users\***\zebra\a.rs`:   `# and #`,
		`/zébra/zebra/a.go`:                                   `#`,
		`~/x, 5 / 6, a//b, http://example.com//a and 50%/h`:   `~/x, 5 / 6, a//b, http://example.com//a and 50%/h`,
		`go test ./internal/... and ../x/y.go`:                `go test ./internal/... and ../x/y.go`,
	} {
		got := HidePaths(text)
		for strings.Contains(got, "path-") {
			i := strings.Index(got, "path-")
			got = got[:i] + "#" + got[i+len("path-")+16:]
		}
		if got != left {
			t.Errorf("%s\nis  %s\nnot %s", text, got, left)
		}
	}
	if a, b := HidePaths(`D:\a\b\`), HidePaths("D:/a/b"); a != b {
		t.Errorf("one path has two references: %s %s", a, b)
	}
	if got := HidePaths("in My Zebra here", "My Zebra"); strings.Contains(got, "Zebra") {
		t.Error(got)
	}
}

func each(all []Record, end error) iter.Seq2[Record, error] {
	return func(yield func(Record, error) bool) {
		for _, r := range all {
			if !yield(r, nil) {
				return
			}
		}
		if end != nil {
			yield(Record{}, end)
		}
	}
}

func TestAnExportHasItsRecordsAndNoPaths(t *testing.T) {
	one := Record{Schema: RecordVersion, Producer: "p", ProducerVersion: "1", OriginID: "o", EventID: "e1", Kind: "p.ended", RunID: "r", At: "2026-01-02T00:00:02.000Z", Evidence: Observed,
		Repo: `D:\My Zebra`, Data: json.RawMessage(`{"n":12345678901234567890,"/zebra/key":1,"says":["in D:\\My Zebra\\x.go:7","/zebra/two/three"]}`)}
	two := one
	two.EventID, two.At, two.Repo, two.Data = "e2", "2026-01-02T00:00:01.000Z", "", nil
	folder := filepath.Join(t.TempDir(), "out")
	m, err := Export(folder, Manifest{Producer: "p", ProducerVersion: "1", Scope: map[string]any{"repo": `D:\zebra`}}, each([]Record{one, two}, nil), func() []string { return []string{`C:\zebra\j is gone`} })
	if err != nil {
		t.Fatal(err)
	}
	raw, err := os.ReadFile(filepath.Join(folder, m.File))
	if err != nil {
		t.Fatal(err)
	}
	said, err := os.ReadFile(filepath.Join(folder, ExportManifest))
	if err != nil {
		t.Fatal(err)
	}
	if text := strings.ToLower(string(raw) + string(said)); strings.Contains(text, "zebra") {
		t.Errorf("a path is in it: %s", text)
	}
	if !strings.Contains(string(raw), "12345678901234567890") || !strings.Contains(string(raw), ":7") {
		t.Errorf("something else changed: %s", raw)
	}
	if m.Records != 2 || m.Kinds["p.ended"] != 2 || m.FirstAt != two.At || m.LastAt != one.At || m.Bytes != int64(len(raw)) || m.SHA256 != Digest(string(raw)) || len(m.Missing) != 1 {
		t.Errorf("%+v", m)
	}
	for line := range strings.Lines(string(raw)) {
		if _, err := Decode([]byte(line)); err != nil {
			t.Error(err)
		}
	}
	if _, err := Export(folder, m, each(nil, nil), func() []string { return nil }); !errors.Is(err, os.ErrExist) {
		t.Errorf("a second export into the folder says %v", err)
	}
}

func TestAnExportThatFailsLeavesNothing(t *testing.T) {
	late := filepath.Join(t.TempDir(), "late")
	if _, err := Export(late, Manifest{}, each(nil, nil), func() []string {
		if err := os.Mkdir(filepath.Join(late, ExportManifest), 0o700); err != nil { // so that it cannot be written
			t.Error(err)
		}
		return nil
	}); err == nil {
		t.Error("an export without a manifest is no fault")
	}
	if _, err := os.Lstat(late); !errors.Is(err, os.ErrNotExist) {
		t.Errorf("without its manifest the folder is still there: %v", err)
	}
	folder, broken := filepath.Join(t.TempDir(), "out"), errors.New("broken")
	if _, err := Export(folder, Manifest{}, each(nil, broken), func() []string { return nil }); !errors.Is(err, broken) {
		t.Error(err)
	}
	if _, err := os.Lstat(folder); !errors.Is(err, os.ErrNotExist) {
		t.Errorf("the folder is still there: %v", err)
	}
}

func TestAnExportKeepsTheNameOfARepository(t *testing.T) {
	for repo, stays := range map[string]bool{"github.com/some/thing": true, "id:0123456789abcdef0123456789abcdef": true, "r": true, `D:\My Zebra`: false, "/zebra/work": false} {
		one := Record{Schema: RecordVersion, Producer: "p", ProducerVersion: "1", OriginID: "or", EventID: "e", Kind: "p.ended", RunID: "r", Evidence: Observed, Repo: repo}
		line, err := portable(one)
		if err != nil {
			t.Fatal(err)
		}
		got, err := Decode(line)
		if err != nil || got.OriginID != "or" || (got.Repo == repo) != stays || !stays && !strings.HasPrefix(got.Repo, "path-") {
			t.Errorf("%s: %+v %v", repo, got, err)
		}
	}
}
