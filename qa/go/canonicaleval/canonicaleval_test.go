package canonicaleval

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestNormalize(t *testing.T) {
	for _, c := range []struct{ in, want string }{
		{"Hello, World!", "hello world"},
		{"<sos/eos> It's 3.14", "it s 3 14"},
		{"a<b\nc>d", "a d"},
		{"<>x", "x"},
		{"2 < 3", "2 3"},
		{"\u0130stanbul", "i stanbul"},
		{"273 \u212a", "273 k"},
		{"Caf\u00e9s", "caf s"},
		{"Cafe\u0301s", "cafe s"},
		{"\uff13 \u00b2 \u00bd \u0663 7", "7"},
		{"Twenty-one\t21\u00a0", "twenty one 21"},
		{"...", ""},
	} {
		if got := Normalize(c.in); got != c.want {
			t.Errorf("Normalize(%q) = %q, want %q", c.in, got, c.want)
		}
	}
}

func TestWordErrorRate(t *testing.T) {
	for _, c := range []struct {
		pairs []pair
		want  float64
	}{
		{[]pair{{"the cat sat on the mat", "the cat sit on mat"}}, 2.0 / 6.0},
		{[]pair{{"the cat sat on the mat", "the cat sit on mat"}, {"hello", "hello there friend"}}, 4.0 / 7.0},
		{[]pair{{"a b c", ""}}, 1},
		{[]pair{{"a b c", "a b c"}}, 0},
	} {
		got, err := wordErrorRate(c.pairs)
		if err != nil || got != c.want {
			t.Errorf("wordErrorRate(%v) = %v, %v, want %v", c.pairs, got, err, c.want)
		}
	}
	if _, err := wordErrorRate([]pair{{"a", "a"}, {"", "b"}}); err == nil {
		t.Error("an empty reference was accepted")
	}
}

func TestPyFloat(t *testing.T) {
	for _, c := range []struct {
		in   float64
		want string
	}{{0, "0.0"}, {2, "2.0"}, {0.2, "0.2"}, {0.0001, "0.0001"}, {0.00001, "1e-05"}, {1e16, "1e+16"}} {
		if got := pyFloat(c.in); got != c.want {
			t.Errorf("pyFloat(%v) = %q, want %q", c.in, got, c.want)
		}
	}
}

func TestStem(t *testing.T) {
	for in, want := range map[string]string{
		"/x/c2.wav": "c2", "a.b.wav": "a.b", ".hidden": ".hidden", "a.": "a.", "dir/c3.wav/": "c3", "": "",
	} {
		if got := stem(in); got != want {
			t.Errorf("stem(%q) = %q, want %q", in, got, want)
		}
	}
}

func corpus(t *testing.T, truth, hyps string) Options {
	t.Helper()
	dir := t.TempDir()
	if err := os.Mkdir(filepath.Join(dir, "_scorer_private"), 0o777); err != nil {
		t.Fatal(err)
	}
	for name, body := range map[string]string{
		filepath.Join("_scorer_private", "id_to_truth.json"): truth,
		"corpus-lock.json": `{"name": "sample"}`,
		"hyps.json":        hyps,
	} {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(body), 0o666); err != nil {
			t.Fatal(err)
		}
	}
	return Options{Corpus: dir, Hyps: filepath.Join(dir, "hyps.json"), Label: "engine", Out: filepath.Join(dir, "new", "report.json"), ReportCorpus: "sample_v1"}
}

func TestRun(t *testing.T) {
	opts := corpus(t, `{
		"c1": {"ground_truth": "The cat sat on the mat.", "group": "notes"},
		"c2": {"ground_truth": "Hello", "group": "chat"},
		"c3": {"ground_truth": "send it", "group": "chat"}
	}`, `[
		{"clip_id": "c1", "hyp": "the cat sit on mat", "dur_s": 30.0, "elapsed_s": 12},
		{"wav": "/x/c2.wav", "hyp": "Hello there, friend", "dur_s": 60, "elapsed_s": 6},
		{"clip_id": "c3", "error": "timeout"},
		{"clip_id": "zz", "hyp": "x", "dur_s": 1, "elapsed_s": 1}
	]`)
	var out strings.Builder
	if err := Run(opts, &out); err != nil {
		t.Fatal(err)
	}
	want := "engine       : engine\n" +
		"corpus       : sample\n" +
		"clips scored : 2  (errors: 1, unmatched: 1)\n" +
		"OVERALL WER  : 57.14%\n" +
		"audio        : 1.5 min\n" +
		"decode       : 0.3 min  (RTF 0.200)\n" +
		"\nby group:\n" +
		"  chat                       200.00%  (1 clips)\n" +
		"  notes                       33.33%  (1 clips)\n" +
		"\nwrote " + opts.Out + "\n"
	if out.String() != want {
		t.Errorf("stdout:\n%q\nwant:\n%q", out.String(), want)
	}
	report, err := os.ReadFile(opts.Out)
	if err != nil {
		t.Fatal(err)
	}
	wantReport := `{
  "engine": "engine",
  "corpus": "sample_v1",
  "clips_scored": 2,
  "errors": 1,
  "unmatched": [
    "zz"
  ],
  "overall_wer": 0.5714285714285714,
  "audio_seconds": 90.0,
  "decode_seconds": 18,
  "rtf": 0.2,
  "by_group": {
    "chat": {
      "wer": 2.0,
      "clips": 1
    },
    "notes": {
      "wer": 0.3333333333333333,
      "clips": 1
    }
  }
}`
	if string(report) != wantReport {
		t.Errorf("report:\n%s\nwant:\n%s", report, wantReport)
	}
}

func TestRunRefuses(t *testing.T) {
	truth := `{"c1": {"ground_truth": "hello", "group": "g"}, "c2": {"ground_truth": "...", "group": "g"}}`
	for name, hyps := range map[string]string{
		"no rows":         `[]`,
		"only errors":     `[{"clip_id": "c1", "error": true}]`,
		"null row":        `[null]`,
		"missing hyp":     `[{"clip_id": "c1", "dur_s": 1, "elapsed_s": 1}]`,
		"null hyp":        `[{"clip_id": "c1", "hyp": null, "dur_s": 1, "elapsed_s": 1}]`,
		"missing dur_s":   `[{"clip_id": "c1", "hyp": "hello", "elapsed_s": 1}]`,
		"zero audio":      `[{"clip_id": "c1", "hyp": "hello", "dur_s": 0, "elapsed_s": 1}]`,
		"empty reference": `[{"clip_id": "c2", "hyp": "hello", "dur_s": 1, "elapsed_s": 1}]`,
		"invalid utf-8":   "[{\"clip_id\": \"c1\", \"hyp\": \"\xff\", \"dur_s\": 1, \"elapsed_s\": 1}]",
	} {
		var out strings.Builder
		if err := Run(corpus(t, truth, hyps), &out); err == nil {
			t.Errorf("%s: accepted, printed %q", name, out.String())
		}
	}
}
