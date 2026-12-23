// Package storage says what a journey run is for, which decides whether its captures are kept.
package storage

import (
	"os"

	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// RunKind is what a run is for: a functional run checks clicks, state and text; a visual run
// captures screens for a person to look at.
type RunKind string

const (
	RunKindFunctional RunKind = "functional"
	RunKindVisual     RunKind = "visual"
)

// WithRunKind returns h with kind bound into its evidence. A visual run's evidence goes to a folder
// of its own, which the end of a passing test does not remove.
func WithRunKind(t owner.TB, h owner.Harness, kind RunKind) owner.Harness {
	t.Helper()
	identity := map[string]any{}
	for key, value := range h.Identity {
		identity[key] = value
	}
	identity["run_kind"] = string(kind)
	h.Identity = identity
	if kind == RunKindVisual {
		dir, err := os.MkdirTemp("", h.App+"-qa-visual-")
		if err != nil {
			t.Fatalf("cannot record QA run kind: %v", err)
		}
		h.EvidenceRoot = dir
	}
	return h
}
