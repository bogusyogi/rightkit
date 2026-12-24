package rightctl

import (
	"fmt"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

type stopper struct {
	testing.TB
	failure string
}

func (s *stopper) Helper() {}
func (s *stopper) Fatalf(format string, args ...any) {
	s.failure = fmt.Sprintf(format, args...)
	runtime.Goexit()
}

type noData struct{}

func (noData) Changed(noData) []string { return nil }

// A change that changed nothing must end before the kill: going on would kill this test program.
func TestAKilledRestoreThatChangedNothingFails(t *testing.T) {
	journey := KilledRestore[bool, noData]{Change: func() (bool, bool) { return true, true }}
	report := filepath.Join(t.TempDir(), "killed.json")
	s := &stopper{}
	done := make(chan struct{})
	go func() {
		defer close(done)
		journey.child(s, report)
	}()
	<-done
	if !strings.Contains(s.failure, "a restore would prove nothing") {
		t.Errorf("failure %q", s.failure)
	}
	if half, found := readKilled(t, report); !found || half.Killing {
		t.Errorf("the report says the kill began: %v %+v", found, half)
	}
}
