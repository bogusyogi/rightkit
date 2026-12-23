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
	Functional RunKind = "functional"
	Visual     RunKind = "visual"
)

// WithRunKind returns h with kind bound into its evidence. A visual run's evidence goes to a folder
// of its own, which the end of a passing test does not remove.
func WithRunKind(h owner.Harness, kind RunKind) owner.Harness {
	identity := map[string]any{}
	for key, value := range h.Identity {
		identity[key] = value
	}
	identity["run_kind"] = string(kind)
	h.Identity = identity
	if kind == Visual {
		dir, err := os.MkdirTemp("", h.App+"-qa-visual-")
		if err != nil {
			panic("cannot record QA run kind: " + err.Error())
		}
		h.EvidenceRoot = dir
	}
	return h
}
