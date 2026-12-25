package rundb

import (
	"crypto/rand"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"slices"
	"time"
)

// RecordVersion is the version of the event record (A3).
const RecordVersion = 1

// Outcomes (A4). Unknown is not final: a later record may still tell the end.
const (
	Pass        = "pass"
	Fail        = "fail"
	Cancelled   = "cancelled"
	Refused     = "refused"
	Changed     = "changed"
	NotRun      = "not-run"
	Timeout     = "timeout"
	Interrupted = "interrupted"
	Unknown     = "unknown"
)

// FinalOutcomes are the outcomes that stand once recorded.
var FinalOutcomes = []string{Pass, Fail, Cancelled, Refused, Changed, NotRun, Timeout, Interrupted}

// OutcomeOf gives a recorded word its outcome. A word that is no outcome is
// unknown, never a pass. Interrupted needs proof, so a word alone is not enough
// for it: the caller sets it.
func OutcomeOf(word string) string {
	if word != Interrupted && slices.Contains(FinalOutcomes, word) {
		return word
	}
	return Unknown
}

// Evidence says how a record came to be known (A3).
const (
	Observed = "observed"
	Pattern  = "pattern"
	Inferred = "inferred"
)

// Record is one event (A3). A start and its end are two records with an
// EventID each and one RunID. Data holds what only the producer understands.
type Record struct {
	Schema          int             `json:"schema_version"`
	Producer        string          `json:"producer"`
	ProducerVersion string          `json:"producer_version"`
	OriginID        string          `json:"origin_id,omitempty"`
	EventID         string          `json:"event_id"`
	Kind            string          `json:"kind"`
	RunID           string          `json:"run_id,omitempty"`
	ParentRunID     string          `json:"parent_run_id,omitempty"` // the run that started this one
	SessionID       string          `json:"session_id,omitempty"`
	SourceSeq       *int64          `json:"source_seq,omitempty"`
	At              string          `json:"at,omitempty"`
	DurationMS      *float64        `json:"duration_ms,omitempty"`
	Outcome         string          `json:"outcome,omitempty"`
	Evidence        string          `json:"evidence"`
	Repo            string          `json:"repo,omitempty"` // as RepoOf names it; a path in older records
	Commit          string          `json:"commit,omitempty"`
	Tree            string          `json:"tree,omitempty"`
	Harness         string          `json:"harness,omitempty"`
	HarnessVersion  string          `json:"harness_version,omitempty"`
	Model           string          `json:"model,omitempty"`
	Turn            string          `json:"turn,omitempty"`
	ToolCallID      string          `json:"tool_call_id,omitempty"`
	Attempt         string          `json:"attempt,omitempty"`
	GateRunID       string          `json:"gate_run_id,omitempty"`
	Data            json.RawMessage `json:"data,omitempty"`
}

// ErrNewerRecord says that a record was written by a newer version of A3.
var ErrNewerRecord = errors.New("the record is of a newer version")

// Check says why a record cannot be used, or nil.
func (r Record) Check() error {
	switch {
	case r.Schema > RecordVersion:
		return ErrNewerRecord
	case r.Schema != RecordVersion:
		return errors.New("the record has no version")
	case r.Producer == "" || r.ProducerVersion == "" || r.EventID == "" || r.Kind == "":
		return errors.New("the record lacks its producer, id or kind")
	case r.RunID == "" && r.SessionID == "":
		return errors.New("the record names no run and no session")
	case r.Evidence != Observed && r.Evidence != Pattern && r.Evidence != Inferred:
		return errors.New("the record does not say how it is known")
	case r.Outcome != "" && r.Outcome != Unknown && !slices.Contains(FinalOutcomes, r.Outcome):
		return errors.New("the record has an outcome that is none")
	}
	return nil
}

// NewID is a 128-bit id for a live event or a run: the time in milliseconds in
// 48 bits, then 80 random ones. New ids stand together in an index, so that a
// large database takes them in with few writes.
func NewID() string {
	var raw [16]byte
	binary.BigEndian.PutUint64(raw[:], uint64(time.Now().UnixMilli())<<16)
	_, _ = rand.Read(raw[6:]) // it never fails on the systems the products run on
	return hex.EncodeToString(raw[:])
}

// ImportedID is the id of an event read from a source: the same source,
// generation and position always give the same id.
func ImportedID(producer, origin, source, generation, position string) string {
	joined, _ := json.Marshal([]string{producer, origin, source, generation, position})
	return Digest(string(joined))
}

// Stamp writes a time as the record does: UTC, in milliseconds.
func Stamp(at time.Time) string { return at.UTC().Format("2006-01-02T15:04:05.000Z") }
