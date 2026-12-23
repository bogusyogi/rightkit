// Package overlayqa is the Go form of overlay_qa.rs, the parts journeys use: an ordered step
// report that prints when a journey fails.
package overlayqa

import (
	"encoding/json"
	"fmt"
	"os"

	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// StepReport keeps one named observation per step, in order.
type StepReport struct {
	Title string
	// Steps are {name, ok, data}.
	Steps []map[string]any
}

// NewStepReport returns an empty report titled title. Call `defer report.Close(t)` next.
func NewStepReport(title string) *StepReport {
	return &StepReport{Title: title, Steps: []map[string]any{}}
}

// Add records one step.
func (r *StepReport) Add(name string, ok bool, data any) {
	r.Steps = append(r.Steps, map[string]any{"name": name, "ok": ok, "data": data})
}

// Close prints the steps when the journey failed or is panicking. It must be deferred directly,
// or it cannot see a panic.
func (r *StepReport) Close(t owner.TB) {
	p := recover()
	if p != nil || (t != nil && t.Failed()) {
		text, err := json.MarshalIndent(r.Steps, "", "  ")
		if err != nil {
			text = []byte(fmt.Sprintf("%+v", r.Steps))
		}
		fmt.Fprintf(os.Stderr, "%s steps so far:\n%s\n", r.Title, text)
	}
	if p != nil {
		panic(p)
	}
}
