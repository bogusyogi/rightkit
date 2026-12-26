// Package canonicaleval scores speech-recognition hypotheses against a canonical evaluation corpus (a
// folder with _scorer_private/id_to_truth.json and corpus-lock.json) and writes the report the way the
// earlier Python scorer wrote it. The folder, the hypotheses and the names in the report come from the
// caller.
package canonicaleval

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"unicode/utf8"
)

type Options struct {
	Corpus string
	Hyps   string
	Label  string
	Out    string
	// ReportCorpus is the corpus name the report states.
	ReportCorpus string
}

type object = map[string]json.RawMessage

type total struct {
	sum        float64
	fractional bool
}

func (t *total) add(raw json.RawMessage) error {
	var value *float64
	if err := json.Unmarshal(raw, &value); err != nil || value == nil {
		return fmt.Errorf("not a number: %s", raw)
	}
	t.sum += *value
	t.fractional = t.fractional || bytes.ContainsAny(raw, ".eE")
	return nil
}

func (t total) json() string {
	if t.fractional {
		return pyFloat(t.sum)
	}
	return strconv.FormatFloat(t.sum, 'f', 0, 64)
}

func Run(opts Options, stdout io.Writer) error {
	corpus := expandUser(opts.Corpus)

	var truth object
	if err := readJSON(filepath.Join(corpus, "_scorer_private", "id_to_truth.json"), &truth); err != nil {
		return err
	}
	if truth == nil {
		return errors.New("id_to_truth.json is not an object")
	}
	var hyps []object
	if err := readJSON(expandUser(opts.Hyps), &hyps); err != nil {
		return err
	}

	errored := 0
	for i, h := range hyps {
		if h == nil {
			return fmt.Errorf("hyps[%d] is not an object", i)
		}
		if truthy(h["error"]) {
			errored++
		}
	}

	var rows []pair
	var missing []string
	var audio, elapsed total
	groups := map[string][]pair{}
	for i, h := range hyps {
		if truthy(h["error"]) {
			continue
		}
		clip, known, err := clipID(h)
		if err != nil {
			return fmt.Errorf("hyps[%d]: %w", i, err)
		}
		var entry object
		if raw, found := truth[clip]; known && found {
			if err := json.Unmarshal(raw, &entry); err != nil {
				return fmt.Errorf("truth entry %q: %w", clip, err)
			}
		}
		if entry == nil {
			if known {
				missing = append(missing, pyString(clip))
			} else {
				missing = append(missing, string(h["clip_id"]))
			}
			continue
		}
		reference, err := text(entry, "ground_truth")
		if err != nil {
			return fmt.Errorf("truth entry %q: %w", clip, err)
		}
		hypothesis, err := text(h, "hyp")
		if err != nil {
			return fmt.Errorf("hyps[%d]: %w", i, err)
		}
		group, err := text(entry, "group")
		if err != nil {
			return fmt.Errorf("truth entry %q: %w", clip, err)
		}
		if err := audio.add(h["dur_s"]); err != nil {
			return fmt.Errorf("hyps[%d] dur_s: %w", i, err)
		}
		if err := elapsed.add(h["elapsed_s"]); err != nil {
			return fmt.Errorf("hyps[%d] elapsed_s: %w", i, err)
		}
		row := pair{Normalize(reference), Normalize(hypothesis)}
		rows = append(rows, row)
		groups[group] = append(groups[group], row)
	}

	if len(rows) == 0 {
		return errors.New("no scorable pairs — check that hyps came from the canonical corpus")
	}
	overall, err := wordErrorRate(rows)
	if err != nil {
		return err
	}
	if audio.sum == 0 {
		return errors.New("audio duration is zero: RTF is undefined")
	}
	var lock object
	if err := readJSON(filepath.Join(corpus, "corpus-lock.json"), &lock); err != nil {
		return err
	}
	name, err := text(lock, "name")
	if err != nil {
		return fmt.Errorf("corpus-lock.json: %w", err)
	}
	rtf := elapsed.sum / audio.sum

	fmt.Fprintf(stdout, "engine       : %s\n", opts.Label)
	fmt.Fprintf(stdout, "corpus       : %s\n", name)
	fmt.Fprintf(stdout, "clips scored : %d  (errors: %d, unmatched: %d)\n", len(rows), errored, len(missing))
	fmt.Fprintf(stdout, "OVERALL WER  : %.2f%%\n", overall*100)
	fmt.Fprintf(stdout, "audio        : %.1f min\n", audio.sum/60)
	fmt.Fprintf(stdout, "decode       : %.1f min  (RTF %.3f)\n", elapsed.sum/60, rtf)
	fmt.Fprint(stdout, "\nby group:\n")

	names := make([]string, 0, len(groups))
	for group := range groups {
		names = append(names, group)
	}
	slices.Sort(names)
	var perGroup []member
	for _, group := range names {
		rate, err := wordErrorRate(groups[group])
		if err != nil {
			return err
		}
		clips := len(groups[group])
		perGroup = append(perGroup, member{group, pyObject(2, []member{
			{"wer", pyFloat(rate)},
			{"clips", strconv.Itoa(clips)},
		})})
		fmt.Fprintf(stdout, "  %-26s %6.2f%%  (%d clips)\n", group, rate*100, clips)
	}

	if opts.Out == "" {
		return nil
	}
	out := filepath.Clean(expandUser(opts.Out))
	if err := os.MkdirAll(filepath.Dir(out), 0o777); err != nil {
		return err
	}
	report := pyObject(0, []member{
		{"engine", pyString(opts.Label)},
		{"corpus", pyString(opts.ReportCorpus)},
		{"clips_scored", strconv.Itoa(len(rows))},
		{"errors", strconv.Itoa(errored)},
		{"unmatched", pyContainer(1, "[", missing, "]")},
		{"overall_wer", pyFloat(overall)},
		{"audio_seconds", audio.json()},
		{"decode_seconds", elapsed.json()},
		{"rtf", pyFloat(rtf)},
		{"by_group", pyObject(1, perGroup)},
	})
	if err := os.WriteFile(out, []byte(report), 0o666); err != nil {
		return err
	}
	fmt.Fprintf(stdout, "\nwrote %s\n", out)
	return nil
}

func readJSON(path string, into any) error {
	data, err := os.ReadFile(path)
	if err != nil {
		return err
	}
	if !utf8.Valid(data) {
		return fmt.Errorf("%s: not valid UTF-8", path)
	}
	if err := json.Unmarshal(data, into); err != nil {
		return fmt.Errorf("%s: %w", path, err)
	}
	return nil
}

func text(from object, key string) (string, error) {
	var value *string
	raw, found := from[key]
	if !found {
		return "", fmt.Errorf("missing %q", key)
	}
	if err := json.Unmarshal(raw, &value); err != nil || value == nil {
		return "", fmt.Errorf("%q is not a string", key)
	}
	return *value, nil
}

func truthy(raw json.RawMessage) bool {
	var value any
	if len(raw) == 0 {
		return false
	}
	if err := json.Unmarshal(raw, &value); err != nil {
		return true
	}
	switch v := value.(type) {
	case nil:
		return false
	case bool:
		return v
	case float64:
		return v != 0
	case string:
		return v != ""
	case []any:
		return len(v) > 0
	case map[string]any:
		return len(v) > 0
	}
	return true
}

func clipID(h object) (string, bool, error) {
	if raw := h["clip_id"]; truthy(raw) {
		switch raw[0] {
		case '"':
			id, err := text(h, "clip_id")
			return id, true, err
		case '{', '[':
			return "", false, errors.New("clip_id is not a string")
		}
		return "", false, nil
	}
	if _, found := h["wav"]; !found {
		return "", true, nil
	}
	wav, err := text(h, "wav")
	if err != nil {
		return "", false, err
	}
	return stem(wav), true, nil
}

func stem(path string) string {
	name := ""
	for _, part := range strings.Split(filepath.ToSlash(path), "/") {
		if part != "" && part != "." {
			name = part
		}
	}
	if dot := strings.LastIndexByte(name, '.'); dot > 0 && dot < len(name)-1 {
		return name[:dot]
	}
	return name
}

func expandUser(path string) string {
	if path != "~" && !strings.HasPrefix(path, "~/") && !strings.HasPrefix(path, "~"+string(os.PathSeparator)) {
		return path
	}
	home, err := os.UserHomeDir()
	if err != nil {
		return path
	}
	return filepath.Join(home, path[1:])
}
