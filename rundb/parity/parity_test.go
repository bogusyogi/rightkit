package parity

import (
	"bytes"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/rundb"
)

// The cases hold records as a writer makes them, but for the lines that are wrong on purpose.
func TestTheCasesHoldRecords(t *testing.T) {
	cases, err := Cases()
	if err != nil {
		t.Fatal(err)
	}
	seen, kinds := map[string]bool{}, map[string]int{}
	for _, c := range cases {
		if seen[c.Name] {
			t.Errorf("two cases are called %q", c.Name)
		}
		seen[c.Name] = true
		files, unread := map[string]string{}, 0
		for i, s := range c.Steps {
			if s.Replace {
				files[s.File] = ""
			}
			files[s.File] += s.Text
			for _, r := range s.Want {
				kinds[r.Row]++
			}
			if i == len(c.Steps)-1 {
				for _, r := range s.Want {
					if r.Row == Unread {
						unread++
					}
				}
				if len(Compare(s.Want, s.Want)) > 0 || len(s.Want) == 0 {
					t.Errorf("%s: its last rows cannot be compared: %v", c.Name, Compare(s.Want, s.Want))
				}
			}
		}
		for _, text := range files {
			for line := range strings.Lines(text) {
				if strings.TrimSpace(line) == "" {
					continue
				}
				if _, err := rundb.Decode([]byte(line)); err != nil {
					unread--
				}
			}
		}
		if unread != 0 {
			t.Errorf("%s: %d more lines are expected to be unread than are", c.Name, unread)
		}
	}
	for _, kind := range []string{Run, Problem, Handover, Conflict, Unread} {
		if kinds[kind] == 0 {
			t.Errorf("no case has a row of the kind %s", kind)
		}
	}
}

func TestCompareNamesEveryDifference(t *testing.T) {
	ms, longer := 3.0, 4.0
	a := []Row{{Row: Run, Origin: "o", Run: "1", Outcome: "fail", MS: &ms}, {Row: Run, Origin: "o", Run: "2", Outcome: "pass"}, {Row: Problem, Signature: "s"}}
	same := 3.0
	b := []Row{{Row: Problem, Signature: "s"}, {Row: Run, Origin: "o", Run: "2", Outcome: "pass"}, {Row: Run, Origin: "o", Run: "1", Outcome: "fail", MS: &same}}
	if got := Compare(a, b); len(got) > 0 {
		t.Errorf("another order is a difference: %v", got)
	}
	b[2].Outcome, b[2].MS = "pass", &longer
	b[1].Origin = "p" // the totals are the same
	b[0].Device = "far"
	want := "problem |  |  | s: only the first has it\nproblem | far |  | s: only the second has it\nrun o 1: outcome \"fail\" and \"pass\", ms 3 and 4\nrun o 2: only the first has it\nrun p 2: only the second has it"
	if got := strings.Join(Compare(a, b), "\n"); got != want {
		t.Errorf("got\n%s\nwant\n%s", got, want)
	}
	if got := Compare(a, append(a, a[0])); len(got) != 1 || !strings.Contains(got[0], "twice") {
		t.Errorf("a row that is there twice: %v", got)
	}
}

func TestRowsAreReadAsTheyWereWritten(t *testing.T) {
	cases, err := Cases()
	if err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		rows := c.Steps[len(c.Steps)-1].Want
		var out bytes.Buffer
		if err := Write(&out, rows); err != nil {
			t.Fatal(err)
		}
		got, err := Read(&out)
		if diff := Compare(rows, got); err != nil || len(diff) > 0 {
			t.Errorf("%s: %v %v", c.Name, err, diff)
		}
	}
	for _, wrong := range []string{`{"row":"run","colour":1}`, `{"row":"memory"}`, `{"row":"run"`} {
		if _, err := Read(strings.NewReader(wrong)); err == nil {
			t.Errorf("%s is read", wrong)
		}
	}
}
