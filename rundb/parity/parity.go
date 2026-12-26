// Package parity says whether two readers understand the same run records in the
// same way. A reader writes down what it holds as rows, one JSON object a line;
// two sets of rows are compared by their ids and not by their totals. The cases
// in cases.json have the rows that every reader must give, in any language.
package parity

import (
	"bufio"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"reflect"
	"slices"
	"strings"
)

// Format is the version of the rows and of the cases.
const Format = 1

// What a Row is about.
const (
	Run      = "run"      // one attempt: a retry is a row of its own
	Problem  = "problem"  // one fault of one check, in one repository on one device
	Handover = "handover" // a call that went to an older release; never a run
	Conflict = "conflict" // a record whose id another record already has, or a second start or end
	Unread   = "unread"   // a line that is torn, or of a newer version
)

// Row is one thing that a reader holds. What was not observed is left out.
type Row struct {
	Row string `json:"row"`

	// Of a run. Start and End are the ids of its two records. A run without an
	// end is unknown, or interrupted where its own device proved that.
	Origin   string   `json:"origin,omitempty"`
	Run      string   `json:"run,omitempty"`
	Start    string   `json:"start,omitempty"`
	End      string   `json:"end,omitempty"`
	At       string   `json:"at,omitempty"`
	Session  string   `json:"session,omitempty"`
	Repo     string   `json:"repo,omitempty"`
	Source   string   `json:"source,omitempty"`
	Name     string   `json:"name,omitempty"`
	Tool     string   `json:"tool,omitempty"`
	Version  string   `json:"version,omitempty"`
	Outcome  string   `json:"outcome,omitempty"`
	Decision string   `json:"decision,omitempty"`
	Code     string   `json:"code,omitempty"`
	MS       *float64 `json:"ms,omitempty"`
	Gate     string   `json:"gate,omitempty"`
	Parent   string   `json:"parent,omitempty"`
	Replaced bool     `json:"replaced,omitempty"` // the run that handed it over answered, and counts
	Checks   []Check  `json:"checks,omitempty"`

	// Of a problem. Device is "" for the one that the reader is on.
	Device    string `json:"device,omitempty"`
	Signature string `json:"signature,omitempty"`
	FirstAt   string `json:"first_at,omitempty"`
	LastAt    string `json:"last_at,omitempty"`
	Count     int    `json:"count,omitempty"`
	PassedAt  string `json:"passed_at,omitempty"` // the latest pass after LastAt; it is open without one

	// Of a hand-over.
	To       string `json:"to,omitempty"`
	Answered string `json:"answered,omitempty"` // yes or no

	// Of a conflict: half the SHA-256 of the line that was set aside.
	Event  string `json:"event,omitempty"`
	Digest string `json:"digest,omitempty"`

	// Of an unread line: File is relative to the journal.
	File   string `json:"file,omitempty"`
	Offset int64  `json:"offset,omitempty"`
	Why    string `json:"why,omitempty"` // torn or newer
}

// Check is one check inside a run, in the order of its record.
type Check struct {
	Name     string  `json:"name"`
	MS       float64 `json:"ms"`
	Outcome  string  `json:"outcome"`
	Decision string  `json:"decision,omitempty"`
	Code     string  `json:"code,omitempty"`
}

func (r Row) key() string {
	switch r.Row {
	case Run, Handover:
		return strings.Join([]string{r.Row, r.Origin, r.Run}, " ")
	case Problem:
		return strings.Join([]string{r.Row, r.Device, r.Repo, r.Signature}, " | ")
	case Conflict:
		return strings.Join([]string{r.Row, r.Event, r.Digest}, " ")
	}
	return fmt.Sprint(r.Row, " ", r.File, " ", r.Offset)
}

// Compare gives a line for each row that only one side has or that differs, in
// a fixed order. No lines mean that both hold the same.
func Compare(want, got []Row) []string {
	var out []string
	index := func(side string, rows []Row) map[string]Row {
		all := make(map[string]Row, len(rows))
		for _, r := range rows {
			if _, twice := all[r.key()]; twice {
				out = append(out, r.key()+": "+side+" has it twice")
			}
			all[r.key()] = r
		}
		return all
	}
	a, b := index("the first", want), index("the second", got)
	for key, one := range a {
		if two, there := b[key]; !there {
			out = append(out, key+": only the first has it")
		} else if !reflect.DeepEqual(one, two) {
			out = append(out, key+": "+differ(one, two))
		}
	}
	for key := range b {
		if _, there := a[key]; !there {
			out = append(out, key+": only the second has it")
		}
	}
	slices.Sort(out)
	return out
}

func differ(one, two Row) string {
	var words []string
	a, b := reflect.ValueOf(one), reflect.ValueOf(two)
	for i := range a.NumField() {
		if x, y := a.Field(i).Interface(), b.Field(i).Interface(); !reflect.DeepEqual(x, y) {
			left, _ := json.Marshal(x)
			right, _ := json.Marshal(y)
			words = append(words, fmt.Sprintf("%s %s and %s", strings.ToLower(a.Type().Field(i).Name), left, right))
		}
	}
	return strings.Join(words, ", ")
}

// Write writes rows, one a line.
func Write(w io.Writer, rows []Row) error {
	out := bufio.NewWriter(w)
	encoder := json.NewEncoder(out)
	encoder.SetEscapeHTML(false)
	for _, r := range rows {
		if err := encoder.Encode(r); err != nil {
			return err
		}
	}
	return out.Flush()
}

// Read reads what Write wrote. A field that is not known here is an error: two
// readers of different formats must not seem to agree.
func Read(r io.Reader) ([]Row, error) {
	decoder := json.NewDecoder(r)
	decoder.DisallowUnknownFields()
	var all []Row
	for {
		var one Row
		if err := decoder.Decode(&one); errors.Is(err, io.EOF) {
			return all, nil
		} else if err != nil {
			return nil, err
		}
		if !slices.Contains([]string{Run, Problem, Handover, Conflict, Unread}, one.Row) {
			return nil, fmt.Errorf("a row is of no kind that is known: %q", one.Row)
		}
		all = append(all, one)
	}
}

// Case is a journal that grows, and the rows that a reader must have after it.
type Case struct {
	Name string `json:"name"`
	// Devices names the device of an origin. The origin "here" is of the one that
	// the reader is on, and every other origin is a device of its own.
	Devices map[string]string `json:"devices,omitempty"`
	Steps   []Step            `json:"steps"`
}

// Step adds Text to a file of the journal, or puts it in the file's place. Want
// is nil where only the end of the case is asked.
type Step struct {
	File    string `json:"file"`
	Text    string `json:"text"`
	Replace bool   `json:"replace,omitempty"`
	Want    []Row  `json:"want,omitempty"`
}

//go:embed cases.json
var raw []byte

// Cases are all of them.
func Cases() ([]Case, error) {
	var all struct {
		Format int    `json:"format"`
		Cases  []Case `json:"cases"`
	}
	decoder := json.NewDecoder(strings.NewReader(string(raw)))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&all); err != nil {
		return nil, err
	}
	if all.Format != Format {
		return nil, fmt.Errorf("the cases have format %d, not %d", all.Format, Format)
	}
	return all.Cases, nil
}

// Totals counts rows for a person: runs by device and outcome, and the rest.
func Totals(rows []Row) []string {
	counts := map[string]int{}
	for _, r := range rows {
		switch {
		case r.Row == Run && r.Replaced:
			counts["run "+r.Origin+" replaced"]++
		case r.Row == Run:
			counts["run "+r.Origin+" "+r.Outcome]++
		case r.Row == Problem && r.PassedAt == "":
			counts["problem "+r.Device+" open"]++
		case r.Row == Problem:
			counts["problem "+r.Device+" recovered"]++
		default:
			counts[r.Row]++
		}
	}
	var out []string
	for _, name := range slices.Sorted(maps.Keys(counts)) {
		out = append(out, fmt.Sprintf("%d %s", counts[name], strings.Join(strings.Fields(name), " ")))
	}
	return out
}
