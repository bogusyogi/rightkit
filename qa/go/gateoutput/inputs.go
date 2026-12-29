package gateoutput

import (
	"github.com/bogusyogi/rightkit/qa/go/internal/jsondoc"

	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
)

// The gate materializes the verified stored files once per Go module at
// <module root>/.gate-inputs/<workspace>/<rel> and writes <module root>/.gate-inputs/manifest.json.
// RustRight runs each Go test binary with cwd = its package directory, so the module root is derived
// from the working directory (see ModuleRoot). ResolveInput is the one reader every QA package uses
// (qa/go/hostbin included) for a logical "<workspace-id>/<output-name>" reference, returning Resolved.
const (
	inputsDir      = ".gate-inputs"
	manifestName   = "manifest.json"
	manifestSchema = "rightkit.gate-inputs/1"
)

// ModuleRoot returns the nearest directory at or above cwd that holds a go.mod file, stopping at the
// first one. It never looks above that directory, reads no environment variable, and a cwd outside
// every module is a CodeNoModule error.
func ModuleRoot(cwd string) (string, error) {
	dir, err := filepath.Abs(cwd)
	if err != nil {
		return "", fail(CodeNoModule, "", "cannot make the working directory %q absolute: %v", cwd, err)
	}
	for {
		if st, err := os.Stat(filepath.Join(dir, "go.mod")); err == nil && st.Mode().IsRegular() {
			return dir, nil
		}
		parent := filepath.Dir(dir)
		if parent == dir {
			return "", fail(CodeNoModule, "", "the working directory %q is not inside a Go module (no go.mod at or above it)", cwd)
		}
		dir = parent
	}
}

// IsGap reports whether err says the gate provided nothing (no module, no manifest or no entry),
// as opposed to provided something unacceptable.
func IsGap(err error) bool {
	var ge *Error
	if !errors.As(err, &ge) {
		return false
	}
	return ge.Code == CodeNoModule || ge.Code == CodeNoManifest || ge.Code == CodeNoEntry
}

type inputEntry struct {
	Workspace string `json:"workspace"`
	Rel       string `json:"rel"`
	SHA256    string `json:"sha256"`
}

type inputManifest struct {
	Schema  string       `json:"schema"`
	Commit  string       `json:"commit"`
	Entries []inputEntry `json:"entries"`
}

// ResolveInput resolves ref against <moduleRoot>/.gate-inputs/manifest.json for exactly commit (the
// gate's GATE_COMMIT), where moduleRoot is ModuleRoot(cwd); cwd is the working directory (any
// directory inside the module). The manifest must be the one schema for that commit, exactly one entry may carry the
// reference, every path component from .gate-inputs down must be a real (non-symlink) entry, the
// file must be regular, and its SHA-256 must equal the manifest's. Nothing is built.
func ResolveInput(cwd, commit, ref string) (Resolved, error) {
	r, err := ParseRef(ref)
	if err != nil {
		return Resolved{}, err
	}
	if !isCommit(commit) {
		return Resolved{}, fail(CodeUnverified, ref, "the gate commit %q is not a full 40-hex commit id", commit)
	}
	modRoot, err := ModuleRoot(cwd)
	if err != nil {
		var ge *Error
		if errors.As(err, &ge) {
			ge.Ref = ref
		}
		return Resolved{}, err
	}
	root := filepath.Join(modRoot, inputsDir)
	raw, err := os.ReadFile(filepath.Join(root, manifestName))
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return Resolved{}, fail(CodeNoManifest, ref, "%s/%s is missing at the module root %s; the gate provided no stored inputs", inputsDir, manifestName, modRoot)
		}
		return Resolved{}, fail(CodeBadRecord, ref, "cannot read %s/%s: %v", inputsDir, manifestName, err)
	}
	if err := jsondoc.Check(raw); err != nil {
		return Resolved{}, fail(CodeBadRecord, ref, "%s: %v", manifestName, err)
	}
	var m inputManifest
	dec := json.NewDecoder(strings.NewReader(string(raw)))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&m); err != nil {
		return Resolved{}, fail(CodeBadRecord, ref, "%s is not the expected document: %v", manifestName, err)
	}
	if _, err := dec.Token(); !errors.Is(err, io.EOF) {
		return Resolved{}, fail(CodeBadRecord, ref, "%s has data after the document", manifestName)
	}
	if m.Schema != manifestSchema {
		return Resolved{}, fail(CodeBadRecord, ref, "%s schema %q, want %q", manifestName, m.Schema, manifestSchema)
	}
	if m.Commit != commit {
		return Resolved{}, fail(CodeUnverified, ref, "%s is for commit %q, not %s", manifestName, m.Commit, commit)
	}
	var hits []inputEntry
	for _, e := range m.Entries {
		if e.Workspace == r.Workspace && e.Rel == r.Name {
			hits = append(hits, e)
		}
	}
	switch len(hits) {
	case 0:
		return Resolved{}, fail(CodeNoEntry, ref, "%s has no entry for workspace %q output %q; declare it as a gate input (never build it here)", manifestName, r.Workspace, r.Name)
	case 1:
	default:
		return Resolved{}, fail(CodeAmbiguous, ref, "%s has %d entries for it; refusing to pick one", manifestName, len(hits))
	}
	want := hits[0].SHA256
	if !isHex64(want) {
		return Resolved{}, fail(CodeUnverified, ref, "%s records no valid SHA-256 (%q)", manifestName, want)
	}
	cur := root
	if st, err := os.Lstat(cur); err != nil || !st.IsDir() {
		return Resolved{}, fail(CodeMissing, ref, "%s is not a directory", cur)
	}
	parts := append([]string{r.Workspace}, strings.Split(r.Name, "/")...)
	for i, p := range parts {
		cur = filepath.Join(cur, p)
		st, err := os.Lstat(cur)
		if err != nil {
			return Resolved{}, fail(CodeMissing, ref, "%s cannot be read: %v", cur, err)
		}
		if st.Mode()&os.ModeSymlink != 0 {
			return Resolved{}, fail(CodeUnverified, ref, "%s is a symlink", cur)
		}
		last := i == len(parts)-1
		if last && !st.Mode().IsRegular() {
			return Resolved{}, fail(CodeUnverified, ref, "%s is not a regular file", cur)
		}
		if !last && !st.IsDir() {
			return Resolved{}, fail(CodeUnverified, ref, "%s is not a directory", cur)
		}
	}
	abs, err := filepath.Abs(cur)
	if err != nil {
		return Resolved{}, fail(CodeUnverified, ref, "cannot make %s absolute: %v", cur, err)
	}
	f, err := os.Open(abs)
	if err != nil {
		return Resolved{}, fail(CodeMissing, ref, "%s cannot be opened: %v", abs, err)
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return Resolved{}, fail(CodeUnverified, ref, "%s cannot be read: %v", abs, err)
	}
	got := hex.EncodeToString(h.Sum(nil))
	if got != want {
		return Resolved{}, fail(CodeDigestMismatch, ref, "%s hashes to %s, not the %s the gate recorded for %s", abs, got, want, commit)
	}
	return Resolved{Workspace: r.Workspace, Name: r.Name, Step: "gate-inputs", Path: abs, SHA256: got, verified: true}, nil
}
