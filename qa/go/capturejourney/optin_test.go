package capturejourney

import (
	"flag"
	"fmt"
	"runtime"
	"strings"
	"testing"
)

var auditGate = OptIn("does nothing")

type auditRecorder struct {
	testing.TB
	skipped, failure string
	failed           bool
	cleanup          func()
}

func (r *auditRecorder) Helper()          {}
func (r *auditRecorder) Failed() bool     { return r.failed }
func (r *auditRecorder) Cleanup(f func()) { r.cleanup = f }
func (r *auditRecorder) Errorf(format string, args ...any) {
	r.failure = fmt.Sprintf(format, args...)
}
func (r *auditRecorder) Skip(args ...any) {
	r.skipped = fmt.Sprint(args...)
	runtime.Goexit()
}

func gated() (string, bool) {
	r := &auditRecorder{}
	done := make(chan struct{})
	returned := false
	go func() {
		defer close(done)
		auditGate(r)
		returned = true
	}()
	<-done
	return r.skipped, returned
}

func TestAnOptInAuditRunsOnlyWithItsSwitch(t *testing.T) {
	if skipped, returned := gated(); returned || !strings.Contains(skipped, "BLOCKED") {
		t.Errorf("without the switch: went on %v, skipped %q", returned, skipped)
	}
	if err := flag.Set("ignored", "true"); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = flag.Set("ignored", "false") })
	if skipped, returned := gated(); !returned || skipped != "" {
		t.Errorf("with the switch: went on %v, skipped %q", returned, skipped)
	}
}

func TestUnreportedProblemsFailTheTestOnce(t *testing.T) {
	journey := &CaptureJourney{Problems: []string{"a blank frame"}}
	for alreadyFailed, want := range map[bool]bool{false: true, true: false} {
		r := &auditRecorder{failed: alreadyFailed}
		journey.ReportOnExit(r)
		r.cleanup()
		if strings.Contains(r.failure, "a blank frame") != want {
			t.Errorf("already failed %v: failure %q", alreadyFailed, r.failure)
		}
	}
}
