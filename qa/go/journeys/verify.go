package journeys

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"slices"

	"github.com/bogusyogi/rightkit/qa/go/gateoutput"
	"github.com/bogusyogi/rightkit/qa/go/internal/jsondoc"
	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
)

// Verified is what verify prints for a result that is a pass of what Gate stored.
type Verified struct {
	Schema         string   `json:"schema"`
	RunID          string   `json:"run_id"`
	App            string   `json:"app"`
	Platform       string   `json:"platform"`
	Commit         string   `json:"commit"`
	Tree           string   `json:"tree"`
	ManifestSHA256 string   `json:"manifest_sha256"`
	Passed         []string `json:"passed"`
	// NotChecked are the passed journeys without a session that proved Gate's app ran.
	NotChecked []string `json:"app_build_not_checked,omitempty"`
}

// verify says whether file is a finished pass of this checkout and of Gate's records. It plans the run again as execute does and compares
// the result with that plan, so what a result says of itself is never enough. It starts nothing.
func verify(root, file string, stored []string, text []byte, records []gateoutput.Record, m *Manifest) (Verified, error) {
	none := Verified{}
	data, err := os.ReadFile(file)
	if err != nil {
		return none, err
	}
	var r Result
	dec := json.NewDecoder(bytes.NewReader(data))
	dec.DisallowUnknownFields()
	if err := errors.Join(jsondoc.Check(data), dec.Decode(&r)); err != nil {
		return none, fmt.Errorf("not a result: %w", err)
	}
	record := records[0]
	for _, c := range []struct {
		what      string
		got, want string
	}{
		{"schema", r.Schema, Schema}, {"verdict", r.Verdict, Passed}, {"platform", r.Platform, Platform()}, {"app", r.App, m.App},
		{"commit", r.Commit, record.Commit}, {"tree", r.Tree, record.Tree}, {"build digest", r.BuildDigest, record.BuildDigest},
		{"test digest", r.TestDigest, record.TestDigest}, {"manifest", r.ManifestSHA256, digest(text)},
	} {
		if c.got != c.want || c.got == "" && c.what != "build digest" && c.what != "test digest" {
			return none, fmt.Errorf("its %s is %q, not %q", c.what, c.got, c.want)
		}
	}
	if r.RunID == "" || r.EndedAt.Before(r.StartedAt) || r.StartedAt.IsZero() || len(r.Journeys) == 0 {
		return none, errors.New("the run did not finish")
	}
	var ids []string
	for _, o := range r.Journeys {
		ids = append(ids, o.ID)
	}
	picked, err := m.Select(ids, r.Platform)
	if err != nil {
		return none, err
	}
	if len(picked) != len(r.Journeys) {
		return none, errors.New("it names a group as a journey")
	}
	if err := checkCheckout(root, stored, record); err != nil {
		return none, err
	}
	batches, err := plan(record, r.Commit, picked)
	if err != nil {
		return none, err
	}
	under, err := underTest(records, r.Commit, m.Programs, picked)
	if err != nil {
		return none, err
	}
	if len(batches) != len(r.Programs) {
		return none, fmt.Errorf("it ran %d programs, not %d", len(r.Programs), len(batches))
	}
	builds := make([]string, len(picked))
	tests := make([][]string, len(picked))
	for i, b := range batches {
		a := r.Programs[i]
		var names []string
		for _, l := range b.leaves {
			names = append(names, l.test)
			tests[l.row] = append(tests[l.row], l.test)
		}
		build, err := verifyProgram(m.App, i+1, b, a, names, under)
		if err != nil {
			return none, fmt.Errorf("program %d: %w", i+1, err)
		}
		for _, l := range b.leaves {
			if builds[l.row] == "" || builds[l.row] == "matched" {
				builds[l.row] = build
			}
		}
	}
	v := Verified{Schema: r.Schema, RunID: r.RunID, App: r.App, Platform: r.Platform, Commit: r.Commit, Tree: r.Tree, ManifestSHA256: r.ManifestSHA256}
	for i, o := range r.Journeys {
		var names []string
		for _, t := range o.Tests {
			names = append(names, t.Test)
			if t.Status != Passed {
				return none, fmt.Errorf("journey %s: %s is %q", o.ID, t.Test, t.Status)
			}
			if sum, err := observation.Digest(filepath.Join(filepath.Dir(file), filepath.Base(t.Log))); err != nil || sum != t.LogSHA256 {
				return none, fmt.Errorf("journey %s: the summary of %s is missing or changed", o.ID, t.Test)
			}
		}
		if o.Status != Passed || !slices.Equal(names, tests[i]) || o.AppBuild != builds[i] {
			return none, fmt.Errorf("journey %s is no pass of its tests: %s, %v, app build %s", o.ID, o.Status, names, o.AppBuild)
		}
		v.Passed = append(v.Passed, o.ID)
		if builds[i] != "matched" {
			v.NotChecked = append(v.NotChecked, o.ID)
		}
	}
	return v, nil
}

// verifyProgram compares one process with the batch it must have been, and returns what its session says of the app's build.
func verifyProgram(app string, index int, b batch, a Attempt, names []string, under digests) (string, error) {
	switch {
	case a.Program != b.program.Workspace+"/"+b.program.Name || a.SHA256 != b.program.SHA256:
		return "", fmt.Errorf("it is not the %s that Gate stored", b.program.Name)
	case !slices.Equal(a.Tests, names):
		return "", fmt.Errorf("it ran %v, not %v", a.Tests, names)
	case a.Status != Passed || a.Reason != "":
		return "", fmt.Errorf("it is %q: %s", a.Status, a.Reason)
	}
	if !managed(b.policy) {
		if a.Session != nil || a.SessionState != "" {
			return "", errors.New("it has a session that its journeys do not name")
		}
		return "not-checked", nil
	}
	s := a.Session
	if s == nil || a.SessionState != "recorded" {
		return "", errors.New("its session is not recorded")
	}
	// The same reader that judged the session when it closed.
	if err := s.Check(app, b.policy.Reset, s.WorkerPID, names, names); err != nil {
		return "", err
	}
	if why := s.Unqualified(); why != "" {
		return "", errors.New(why)
	}
	if !under.ran(s) {
		return "", errors.New("the session did not run the app and right-ctl that Gate stored")
	}
	if !slices.Equal(a.Unproven, under.unproven(s)) {
		return "", errors.New("it hides a program that nobody compared with Gate")
	}
	return "matched", nil
}

func printVerified(w io.Writer, v Verified) error {
	e := json.NewEncoder(w)
	e.SetIndent("", "  ")
	return e.Encode(v)
}
