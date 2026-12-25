package storetest

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/rundb"
)

// Input names one part of the synthetic sources.
type Input string

const (
	Failure     Input = "a run of a check that fails"
	Pass        Input = "a later run of the same check that passes"
	EndFirst    Input = "the end of a run, before its start"
	StartLater  Input = "the start of that run"
	Conflict    Input = "a second record with the id of the failure's end, saying that it passed"
	Cut         Input = "a whole run, and then a record that is cut off"
	CutRest     Input = "the rest of that record, which ends a second run"
	Rotated     Input = "another file in the place of the one before, with one run that passes"
	Interrupted Input = "the start of a run whose process is gone"
	Unended     Input = "the start of a run of which no process is known"
	Near        Input = "two runs at one moment, one of Gate and one of the product, that nothing links"
)

// Facts are what a product's tables say, in the suite's words. A run counts in
// one of Passed, Failed, Interrupted and Open.
type Facts struct {
	Runs, Passed, Failed, Interrupted, Open int
	OpenProblems, Recovered                 int
	Quarantined                             int
	Linked                                  int // runs that are tied to a run of Gate
}

const secret = "Sup3rS3cretValue42"

// Secrets is one line that holds what must never be stored: a token, a
// password in an address, a variable, an argument and an account's name.
const Secrets = "token=" + secret + " https://me:" + secret + "@host/x?sig=" + secret + " MY_KEY=" + secret + " --password " + secret + " /Users/" + secret + "/x C:\\Users\\" + secret + "\\x"

// Begun is what the Data of a start record holds.
type Begun struct {
	Name  string `json:"name"`
	PID   int    `json:"pid,omitempty"`
	Start int64  `json:"process_start,omitempty"`
}

// Ended is what the Data of an end record holds. A product redacts Says.
type Ended struct {
	Name string `json:"name"`
	Says string `json:"says,omitempty"`
}

var began = time.Date(2026, 1, 2, 3, 4, 5, 0, time.UTC)

func record(run, what string, second int, outcome string, data any) rundb.Record {
	raw, err := json.Marshal(data)
	if err != nil {
		panic(err)
	}
	return rundb.Record{
		Schema: rundb.RecordVersion, Producer: "storetest", ProducerVersion: "1", OriginID: "here",
		EventID: run + "-" + what, Kind: "storetest.run." + what, RunID: run, SessionID: "s",
		At: rundb.Stamp(began.Add(time.Duration(second) * time.Second)), Outcome: outcome, Evidence: rundb.Observed, Data: raw,
	}
}

func start(run, name string, second int) rundb.Record {
	return record(run, "started", second, "", Begun{Name: name})
}

func end(run, name string, second int, outcome string) rundb.Record {
	var says string
	if outcome == rundb.Fail {
		says = "the check failed: " + Secrets
	}
	return record(run, "finished", second, outcome, Ended{Name: name, Says: says})
}

// Records are the A3 records of an input. A product whose sources look
// otherwise writes what they mean in its own form.
func Records(what Input) []rundb.Record {
	switch what {
	case Failure:
		return []rundb.Record{start("r1", "check", 0), end("r1", "check", 1, rundb.Fail)}
	case Pass:
		return []rundb.Record{start("r2", "check", 10), end("r2", "check", 11, rundb.Pass)}
	case EndFirst:
		return []rundb.Record{end("r3", "late", 21, rundb.Pass)}
	case StartLater:
		return []rundb.Record{start("r3", "late", 20)}
	case Conflict:
		return []rundb.Record{end("r1", "check", 1, rundb.Pass)}
	case Cut:
		return []rundb.Record{start("r4", "whole", 30), end("r4", "whole", 31, rundb.Pass), start("r5", "cut", 32), end("r5", "cut", 33, rundb.Pass)}
	case Rotated:
		return []rundb.Record{start("r6", "new file", 40), end("r6", "new file", 41, rundb.Pass)}
	case Interrupted:
		// This process began at another time, so the one that is named is gone.
		pid := os.Getpid()
		return []rundb.Record{record("r7", "started", 50, "", Begun{"killed", pid, rundb.ProcessStart(pid) + 1})}
	case Unended:
		return []rundb.Record{start("r8", "silent", 60)}
	case Near:
		gate, own := end("r9", "gate", 70, rundb.Pass), end("r10", "own", 70, rundb.Pass)
		gate.Producer = "gate"
		return []rundb.Record{start("r9", "gate", 70), start("r10", "own", 70), gate, own}
	}
	panic("there is no such input: " + string(what))
}

const cutAt = 40 // bytes of the last record that Cut leaves away

// Write puts an input into a journal file, as writers and accidents would.
func Write(t *testing.T, file string, what Input) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(file), 0o700); err != nil {
		t.Fatal(err)
	}
	from := what
	if what == CutRest {
		from = Cut
	}
	var raw []byte
	for _, r := range Records(from) {
		line, err := rundb.Encode(r)
		if err != nil {
			t.Fatal(err)
		}
		raw = append(raw, line...)
	}
	how := os.O_APPEND | os.O_CREATE | os.O_WRONLY
	switch what {
	case Cut:
		raw = raw[:len(raw)-cutAt]
	case CutRest:
		raw = raw[len(raw)-cutAt:]
	case Rotated:
		how = os.O_TRUNC | os.O_CREATE | os.O_WRONLY
	}
	f, err := os.OpenFile(file, how, 0o600)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = f.Write(raw); err != nil {
		t.Fatal(err)
	}
	if err = f.Close(); err != nil {
		t.Fatal(err)
	}
}

// facts are the A8 cases that ask what the tables say after some inputs.
var facts = map[string]struct {
	inputs []Input
	want   Facts
}{
	"a failure and then a pass":     {[]Input{Failure, Pass}, Facts{Runs: 2, Passed: 1, Failed: 1, Recovered: 1}},
	"a failure alone":               {[]Input{Failure}, Facts{Runs: 1, Failed: 1, OpenProblems: 1}},
	"an end before its start":       {[]Input{EndFirst, StartLater}, Facts{Runs: 1, Passed: 1}},
	"a start before its end":        {[]Input{StartLater, EndFirst}, Facts{Runs: 1, Passed: 1}},
	"two records with one id":       {[]Input{Failure, Conflict}, Facts{Runs: 1, Failed: 1, OpenProblems: 1, Quarantined: 1}},
	"a record that is cut off":      {[]Input{Cut}, Facts{Runs: 2, Passed: 1, Open: 1}},
	"the rest of a cut-off record":  {[]Input{Cut, CutRest}, Facts{Runs: 2, Passed: 2}},
	"another file in the place":     {[]Input{Failure, Rotated}, Facts{Runs: 2, Passed: 1, Failed: 1, OpenProblems: 1}},
	"a process that is gone":        {[]Input{Interrupted}, Facts{Runs: 1, Interrupted: 1}},
	"a run without an end":          {[]Input{Unended}, Facts{Runs: 1, Open: 1}},
	"two events that are only near": {[]Input{Near}, Facts{Runs: 2, Passed: 2}},
}

func (s *subject) facts() Facts {
	s.t.Helper()
	session, _, err := s.Sync(s.t.Context())
	if err != nil {
		s.t.Fatal(err)
	}
	got, err := s.Facts(s.t.Context(), session.DB)
	if closed := session.Close(); err != nil || closed != nil {
		s.t.Fatal(err, closed)
	}
	return got
}

func runFacts(t *testing.T, sub Subject) {
	for name, c := range facts {
		t.Run(name, func(t *testing.T) {
			for _, each := range []bool{true, false} { // a sync after each input, and one for all
				if !each && slices.Contains(c.inputs, Rotated) {
					continue // the first file would be gone before anything read it
				}
				s := begin(t, sub)
				for _, what := range c.inputs {
					s.feed(what)
					if each {
						s.facts()
					}
				}
				for _, time := range []string{"first", "second"} {
					if got := s.facts(); got != c.want {
						t.Fatalf("%s read, a sync after each input %v:\n got %s\nwant %s", time, each, show(got), show(c.want))
					}
				}
			}
		})
	}
}

func show(f Facts) string { return fmt.Sprintf("%+v", f) }
