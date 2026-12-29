// Package gateoutput resolves an adapter reference "<workspace-id>/<output-name>" against the
// gate's stored-output record (the reply of `gate stored`) for one exact commit, and
// verifies the stored file by re-hashing it. It never builds anything: a missing, unstored,
// ambiguous or mismatching output is a typed error that names the reference.
//
// The record shape:
//
//	{ "commit", "to", "class_a", "workspaces": { "<id>": {
//	    "not_stored": [...], "stored": [ { "step", "class"?, "folder", "sha256": { "<rel>": "<hex>" } } ] } } }
package gateoutput

import (
	"github.com/bogusyogi/rightkit/qa/go/internal/jsondoc"

	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"path"
	"path/filepath"
	"strings"
)

// Code classifies a refusal.
type Code string

const (
	CodeBadRef         Code = "stored_output_bad_ref"
	CodeBadRecord      Code = "stored_output_bad_record"
	CodeUnverified     Code = "stored_output_unverified"
	CodeMissing        Code = "stored_output_missing"
	CodeAmbiguous      Code = "stored_output_ambiguous"
	CodeDigestMismatch Code = "stored_output_digest_mismatch"
	// The gate provided nothing to read (callers report these as a GAP, never a skip).
	CodeNoModule   Code = "stored_output_no_module"
	CodeNoManifest Code = "stored_output_no_manifest"
	CodeNoEntry    Code = "stored_output_no_entry"
)

// Error is the typed refusal. Ref is the reference as the adapter wrote it (empty when the
// refusal is about the record alone).
type Error struct {
	Code   Code
	Ref    string
	Detail string
}

func (e *Error) Error() string {
	if e.Ref == "" {
		return fmt.Sprintf("%s: %s", e.Code, e.Detail)
	}
	return fmt.Sprintf("%s: output %q: %s", e.Code, e.Ref, e.Detail)
}

func fail(code Code, ref, format string, args ...any) error {
	return &Error{Code: code, Ref: ref, Detail: fmt.Sprintf(format, args...)}
}

// Ref is a parsed logical gate output id.
type Ref struct {
	Workspace string
	Name      string
}

func (r Ref) String() string { return r.Workspace + "/" + r.Name }

func workspaceIDOK(s string) bool {
	if s == "" {
		return false
	}
	for _, c := range s {
		ok := c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '.' || c == '_' || c == '-'
		if !ok {
			return false
		}
	}
	return true
}

// ParseRef parses "<workspace-id>/<output-name>". The workspace id is letters, digits, '.', '_'
// or '-'. The output name is the gate's recorded relative path: forward slashes only, no empty,
// "." or ".." segment, no backslash, colon or NUL (so "w/dir/file" is valid, "w//x" is not).
func ParseRef(text string) (Ref, error) {
	bad := func(why string) error {
		return fail(CodeBadRef, text, "must be \"<workspace-id>/<output-name>\": %s", why)
	}
	i := strings.IndexByte(text, '/')
	if i < 0 {
		return Ref{}, bad("no '/'")
	}
	ws, name := text[:i], text[i+1:]
	if !workspaceIDOK(ws) {
		return Ref{}, bad("the workspace id is empty or not letters, digits, '.', '_' or '-'")
	}
	if name == "" || strings.ContainsAny(name, "\\:\x00") {
		return Ref{}, bad("the output name is empty or not a forward-slash relative path")
	}
	for _, seg := range strings.Split(name, "/") {
		if seg == "" || seg == "." || seg == ".." {
			return Ref{}, bad("the output name must have no empty, '.' or '..' segment")
		}
	}
	return Ref{Workspace: ws, Name: name}, nil
}

// Stored is one step's kept output: the folder and the SHA-256 of each file under it by
// relative name. Class is informational.
type Stored struct {
	Step   string            `json:"step"`
	Class  string            `json:"class,omitempty"`
	Folder string            `json:"folder"`
	SHA256 map[string]string `json:"sha256"`
}

// Workspace is what the gate stored for one workspace. Both lists must be present.
type Workspace struct {
	TestsStatus string `json:"tests_status,omitempty"`
	ClassA      string `json:"class_a,omitempty"`
	// BuildStatus is empty in a reply of an older gate.
	BuildStatus string   `json:"build_status,omitempty"`
	NotStored   []string `json:"not_stored"`
	Stored      []Stored `json:"stored"`
}

// Record is the `gate stored` reply.
type Record struct {
	Status      string               `json:"status"`
	Tree        string               `json:"tree"`
	BuildDigest string               `json:"build_digest"`
	TestDigest  string               `json:"test_digest"`
	BuildStatus string               `json:"build_status"`
	TestsStatus string               `json:"tests_status"`
	Commit      string               `json:"commit"`
	To          string               `json:"to"`
	ClassA      string               `json:"class_a"`
	Workspaces  map[string]Workspace `json:"workspaces"`
}

const maxRecordBytes = 64 << 20

// ParseRecord reads one JSON document: duplicate object keys, a second document or trailing bytes
// are refused. A field this reader does not know is let through, since the gate adds fields to its
// reply; Resolve checks every field that it relies on.
func ParseRecord(r io.Reader) (Record, error) {
	data, err := io.ReadAll(io.LimitReader(r, maxRecordBytes+1))
	if err != nil {
		return Record{}, fail(CodeBadRecord, "", "cannot read the record: %v", err)
	}
	if len(data) > maxRecordBytes {
		return Record{}, fail(CodeBadRecord, "", "the record is larger than %d bytes", maxRecordBytes)
	}
	if err := jsondoc.Check(data); err != nil {
		return Record{}, fail(CodeBadRecord, "", "%v", err)
	}
	dec := json.NewDecoder(strings.NewReader(string(data)))
	var rec Record
	if err := dec.Decode(&rec); err != nil {
		return Record{}, fail(CodeBadRecord, "", "not the expected JSON document: %v", err)
	}
	if _, err := dec.Token(); !errors.Is(err, io.EOF) {
		return Record{}, fail(CodeBadRecord, "", "data after the JSON document")
	}
	return rec, nil
}

// Resolved is a stored output whose bytes were re-hashed and matched the gate's digest.
type Resolved struct {
	Workspace string
	Name      string
	Step      string
	Path      string
	SHA256    string
	// verified is set only by Resolve and ResolveInput after the bytes matched the gate's digest, so
	// a Resolved written as a literal from an arbitrary path is never Verified.
	verified bool
}

// Verified reports whether this value came from Resolve or ResolveInput (and so was hash-checked
// against the gate's record), not from a struct literal.
func (r Resolved) Verified() bool { return r.verified && r.Path != "" && isHex64(r.SHA256) }

func isHex64(s string) bool {
	if len(s) != 64 {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f') {
			return false
		}
	}
	return true
}

func isCommit(s string) bool { return len(s) == 40 && isHex64(s+strings.Repeat("0", 24)) }

// Resolve looks ref up in record for exactly commit and verifies the stored file. The record
// must be for commit, Class A must be "pass", the workspace must list stored and not_stored with
// not_stored empty, and exactly one stored entry may carry the output name. The file is opened
// through open (the caller's file access), streamed through SHA-256 and compared with the
// recorded digest. Nothing is ever built.
func Resolve(record Record, commit, ref string, open func(string) (io.ReadCloser, error)) (Resolved, error) {
	r, err := ParseRef(ref)
	if err != nil {
		return Resolved{}, err
	}
	if !isCommit(commit) {
		return Resolved{}, fail(CodeUnverified, ref, "the requested commit %q is not a full 40-hex commit id", commit)
	}
	if record.Commit != commit {
		return Resolved{}, fail(CodeUnverified, ref, "the gate answered for commit %q, not %s", record.Commit, commit)
	}
	if record.ClassA != "pass" {
		return Resolved{}, fail(CodeUnverified, ref, "Class A for %s is %q, not \"pass\"", commit, record.ClassA)
	}
	space, ok := record.Workspaces[r.Workspace]
	if !ok {
		return Resolved{}, fail(CodeMissing, ref, "the gate stored nothing for workspace %q at %s", r.Workspace, commit)
	}
	if space.BuildStatus != "" && space.BuildStatus != "pass" {
		return Resolved{}, fail(CodeUnverified, ref, "workspace %q: its build at %s is %q, not \"pass\"", r.Workspace, commit, space.BuildStatus)
	}
	if space.NotStored == nil || space.Stored == nil {
		return Resolved{}, fail(CodeUnverified, ref, "workspace %q: the gate gave no stored and not_stored lists", r.Workspace)
	}
	if len(space.NotStored) > 0 {
		return Resolved{}, fail(CodeMissing, ref, "workspace %q: the gate keeps no output for step(s) %s", r.Workspace, strings.Join(space.NotStored, ", "))
	}
	var hits []Stored
	for _, s := range space.Stored {
		if s.Step == "" || s.Folder == "" || s.SHA256 == nil {
			return Resolved{}, fail(CodeUnverified, ref, "workspace %q: a stored entry is not {step, folder, sha256}", r.Workspace)
		}
		if _, has := s.SHA256[r.Name]; has {
			hits = append(hits, s)
		}
	}
	switch len(hits) {
	case 0:
		return Resolved{}, fail(CodeMissing, ref, "the gate stored no output %q in workspace %q at %s; declare it as a gate output (never build it here)", r.Name, r.Workspace, commit)
	case 1:
	default:
		steps := make([]string, len(hits))
		for i, h := range hits {
			steps[i] = h.Step
		}
		return Resolved{}, fail(CodeAmbiguous, ref, "stored by %d steps (%s); refusing to pick one", len(hits), strings.Join(steps, ", "))
	}
	hit := hits[0]
	want := hit.SHA256[r.Name]
	if !isHex64(want) {
		return Resolved{}, fail(CodeUnverified, ref, "the gate recorded no valid SHA-256 for %q (%q)", r.Name, want)
	}
	if !filepath.IsAbs(hit.Folder) && !path.IsAbs(hit.Folder) {
		return Resolved{}, fail(CodeUnverified, ref, "the stored folder %q is not absolute", hit.Folder)
	}
	file := filepath.Join(hit.Folder, filepath.FromSlash(r.Name))
	rc, err := open(file)
	if err != nil {
		return Resolved{}, fail(CodeMissing, ref, "%s cannot be opened: %v", file, err)
	}
	h := sha256.New()
	_, copyErr := io.Copy(h, rc)
	closeErr := rc.Close()
	if copyErr != nil {
		return Resolved{}, fail(CodeUnverified, ref, "%s cannot be read: %v", file, copyErr)
	}
	if closeErr != nil {
		return Resolved{}, fail(CodeUnverified, ref, "%s cannot be closed: %v", file, closeErr)
	}
	got := hex.EncodeToString(h.Sum(nil))
	if got != want {
		return Resolved{}, fail(CodeDigestMismatch, ref, "%s hashes to %s, not the %s the gate recorded for %s", file, got, want, commit)
	}
	return Resolved{Workspace: r.Workspace, Name: r.Name, Step: hit.Step, Path: file, SHA256: got, verified: true}, nil
}

// CheckJourneyBuild requires current Gate build and linked-test decisions.
// Historical records remain readable for tools which only inventory artifacts.
func (r Record) CheckJourneyBuild(workspace string) error {
	w, ok := r.Workspaces[workspace]
	if r.Status != "pass" || !isHex64(r.BuildDigest) || (r.TestsStatus == "pass" && !isHex64(r.TestDigest)) || r.To != "build" || !isCommit(r.Tree) || r.BuildStatus != "pass" || (r.TestsStatus != "pass" && r.TestsStatus != "not-required") {
		return fail(CodeUnverified, workspace, "need a complete build and tests for the named tree")
	}
	if !ok || w.BuildStatus != "pass" || (w.ClassA != "" && w.ClassA != "pass") || (w.TestsStatus != "" && w.TestsStatus != "pass" && w.TestsStatus != "not-required") {
		return fail(CodeUnverified, workspace, "missing or unsuccessful workspace decision")
	}
	return nil
}
