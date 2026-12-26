// Package proof is an assertion log for release-claim journeys: every check fails the test with the
// expected value and its source on a mismatch, and writes one evidence note on a match, so the
// receipt shows what was compared with what. The caller passes the expected strings and their
// sources.
package proof

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// Proof is an assertion log bound to one journey's evidence notes.
type Proof struct {
	t      owner.TB
	note   func(string)
	checks int
}

// New is a log that hands each of its evidence lines to note.
func New(t owner.TB, note func(string)) *Proof { return &Proof{t: t, note: note} }

// Checks is the number of assertions that held so far.
func (p *Proof) Checks() int { return p.checks }

func (p *Proof) ok(what, detail, src string) {
	p.checks++
	p.note(fmt.Sprintf("PROVEN %s = %s [%s]", what, detail, src))
}

// Eq checks got == want.
func (p *Proof) Eq(what, got, want, src string) {
	p.t.Helper()
	if got != want {
		p.t.Fatalf("%s: the source renders %q (%s); the live app shows %q", what, want, src, got)
	}
	p.ok(what, fmt.Sprintf("%q", want), src)
}

// Has is whitespace-normalised, case-sensitive containment.
func (p *Proof) Has(what, haystack, needle, src string) {
	p.t.Helper()
	hay := liveapp.Norm(haystack)
	if !strings.Contains(hay, needle) {
		p.t.Fatalf("%s: the source renders %q (%s); the live app shows %q", what, needle, src, hay)
	}
	p.ok(what, fmt.Sprintf("contains %q", needle), src)
}

// Lacks checks that the text does not contain needle (whitespace-normalised, case-sensitive).
func (p *Proof) Lacks(what, haystack, needle, src string) {
	p.t.Helper()
	hay := liveapp.Norm(haystack)
	if strings.Contains(hay, needle) {
		p.t.Fatalf("%s: %q must not appear (%s); the live app shows %q", what, needle, src, hay)
	}
	p.ok(what, fmt.Sprintf("does not contain %q", needle), src)
}

// Yes checks a boolean state read from the live app; shown is the raw reading, printed on failure.
func (p *Proof) Yes(what string, state bool, shown, src string) {
	p.t.Helper()
	if !state {
		p.t.Fatalf("%s (%s); live state: %s", what, src, shown)
	}
	p.ok(what, "true", src)
}

// NotProven records something this journey did not prove. It is never an assertion: it is written to
// the evidence so the receipt cannot be read as covering it.
func (p *Proof) NotProven(what string) { p.note("NOT PROVEN " + what) }

// Note logs text and appends it to notes.txt in dir, the journey's evidence; a note that cannot be written fails the
// test.
func Note(t owner.TB, dir, text string) {
	t.Helper()
	t.Logf("%s", text)
	file, err := os.OpenFile(filepath.Join(dir, "notes.txt"), os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)
	if err == nil {
		_, err = file.WriteString(text + "\n")
		err = errors.Join(err, file.Close())
	}
	if err != nil {
		t.Fatalf("write the journey note: %v", err)
	}
}
