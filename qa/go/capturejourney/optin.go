package capturejourney

import (
	"flag"
	"strings"
	"testing"
)

// OptIn declares the -ignored switch of an opt-in visual audit and returns the gate that skips the test without it; does
// says what the audit does to the computer. Call it once, in a package variable, so go test knows the flag.
func OptIn(does string) func(testing.TB) {
	ignored := flag.Bool("ignored", false, "run the opt-in visual audit: it "+does)
	return func(t testing.TB) {
		t.Helper()
		if !*ignored {
			t.Skip("BLOCKED: opt-in visual audit: " + does + "; run with -args -ignored")
		}
	}
}

// ReportOnExit fails a test that ends with problems it never reported: one that did not reach Finish.
func (j *CaptureJourney) ReportOnExit(t testing.TB) {
	t.Helper()
	t.Cleanup(func() {
		if len(j.Problems) > 0 && !t.Failed() {
			t.Errorf("capture problems:\n%s", strings.Join(j.Problems, "\n"))
		}
	})
}
