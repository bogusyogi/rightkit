package dogfood

import (
	"runtime"
	"strings"
	"testing"
	"time"
)

// A step that exits 0 but leaves a child holding its output pipe is a step that ran.
func TestShKeepsOutputOfAStepWhoseChildHoldsThePipes(t *testing.T) {
	if runtime.GOOS == "windows" {
		t.Skip("uses sh")
	}
	r := &MacRun{Out: t.TempDir()}
	res := r.Sh("pipes", []string{"sh", "-c", "echo ok; sleep 30 &"}, ShOptions{Timeout: 60 * time.Second})
	if !res.HasRC || res.RC != 0 {
		t.Fatalf("exit 0 step reported HasRC=%v RC=%d Err=%q", res.HasRC, res.RC, res.Err)
	}
	if !strings.Contains(res.Out, "ok") {
		t.Fatalf("output erased: %q", res.Out)
	}
}

// A required smoke case the run never supplied is NOT RUN and the record is NOT QUALIFIED.
func TestMissingRequiredSmokeCaseMakesTheRecordNotQualified(t *testing.T) {
	Configure(Product{Mac: MacReport{SmokeCases: []string{"alpha"}, GateCase: "gate", SweepJourney: "sweep"}})
	defer Configure(Product{})
	rec := BuildMacRecord(MacRecordInput{}, nil)
	if !strings.HasPrefix(rec.Verdict, "NOT QUALIFIED") {
		t.Fatalf("verdict %q", rec.Verdict)
	}
	if !strings.Contains(rec.Verdict, "alpha: NOT RUN") {
		t.Fatalf("missing case not named in verdict: %q", rec.Verdict)
	}
}
