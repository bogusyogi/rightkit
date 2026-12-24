package daemon

import (
	"fmt"
	"runtime"
	"strings"
	"testing"
)

type skipper struct{ skipped string }

func (s *skipper) Helper() {}
func (s *skipper) Skip(args ...any) {
	s.skipped = fmt.Sprint(args...)
	runtime.Goexit()
}

func TestTheUsersSuiteIsNotReachedWithoutTheOptIn(t *testing.T) {
	t.Setenv("RK_TEST_OPT_IN", "")
	s := &skipper{}
	returned := false
	done := make(chan struct{})
	go func() {
		defer close(done)
		_, _ = ConnectDefault(s, "RK_TEST_OPT_IN", "no-such-service", "test")
		returned = true
	}()
	<-done
	if returned || !strings.Contains(s.skipped, "BLOCKED") || !strings.Contains(s.skipped, "RK_TEST_OPT_IN=1") {
		t.Errorf("went on %v, skipped %q", returned, s.skipped)
	}
}
