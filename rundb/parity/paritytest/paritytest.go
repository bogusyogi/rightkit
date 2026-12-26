// Package paritytest runs the parity cases against a reader written in Go.
package paritytest

import (
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/rundb/parity"
)

// Reader reads one journal into a store of its own.
type Reader struct {
	Journal string // the folder with the days
	// Read reads what is new and gives all rows.
	Read func() ([]parity.Row, error)
	// Keep keeps the store as it is and gives a function that puts it back: a
	// crash before the import was committed.
	Keep func() (back func() error, err error)
	// Forget removes the store, so that the next Read starts from nothing.
	Forget func() error
}

// Run runs every case. Whether the journal is read at each step or once, read
// again, read after a crash or from nothing, the rows must be the same.
func Run(t *testing.T, open func(t *testing.T, devices map[string]string) Reader) {
	cases, err := parity.Cases()
	if err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			replaced := slices.ContainsFunc(c.Steps, func(s parity.Step) bool { return s.Replace })
			t.Run("at each step", func(t *testing.T) { eachStep(t, c, open(t, c.Devices), !replaced) })
			if !replaced { // the first file would be gone before anything read it
				t.Run("at once", func(t *testing.T) { atOnce(t, c, open(t, c.Devices)) })
			}
		})
	}
}

func eachStep(t *testing.T, c parity.Case, r Reader, fromNothing bool) {
	for i, s := range c.Steps {
		put(t, r, s)
		back, err := r.Keep()
		if err != nil {
			t.Fatal(err)
		}
		r.same(t, s.Want, "step", i+1)
		if err := back(); err != nil {
			t.Fatal(err)
		}
		r.same(t, s.Want, "after a crash before the commit of step", i+1)
		r.same(t, s.Want, "read again after step", i+1)
	}
	if !fromNothing {
		return
	}
	if err := r.Forget(); err != nil {
		t.Fatal(err)
	}
	r.same(t, c.Steps[len(c.Steps)-1].Want, "read from nothing after step", len(c.Steps))
}

func atOnce(t *testing.T, c parity.Case, r Reader) {
	for _, s := range c.Steps {
		put(t, r, s)
	}
	r.same(t, c.Steps[len(c.Steps)-1].Want, "all steps", len(c.Steps))
}

func (r Reader) same(t *testing.T, want []parity.Row, when string, step int) {
	t.Helper()
	got, err := r.Read()
	if err != nil {
		t.Fatalf("%s %d: %v", when, step, err)
	}
	if diff := parity.Compare(want, got); want != nil && len(diff) > 0 {
		t.Fatalf("%s %d; the first is what is expected:\n%s", when, step, strings.Join(diff, "\n"))
	}
}

func put(t *testing.T, r Reader, s parity.Step) {
	t.Helper()
	file := filepath.Join(r.Journal, filepath.FromSlash(s.File))
	if err := os.MkdirAll(filepath.Dir(file), 0o700); err != nil {
		t.Fatal(err)
	}
	how := os.O_APPEND | os.O_CREATE | os.O_WRONLY
	if s.Replace {
		how = os.O_TRUNC | os.O_CREATE | os.O_WRONLY
	}
	f, err := os.OpenFile(file, how, 0o600)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = f.WriteString(s.Text); err != nil {
		t.Fatal(err)
	}
	if err = f.Close(); err != nil {
		t.Fatal(err)
	}
}
