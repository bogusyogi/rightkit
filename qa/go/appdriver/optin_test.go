package appdriver

import (
	"encoding/json"
	"fmt"
	"runtime"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// fixedReply answers every order with the same JSON.
type fixedReply string

func (r fixedReply) Do(string, map[string]any) (json.RawMessage, error) {
	return json.RawMessage(r), nil
}

type skipper struct {
	testing.TB
	skipped string
}

func (s *skipper) Helper()             {}
func (s *skipper) Logf(string, ...any) {}
func (s *skipper) Skip(args ...any) {
	s.skipped = fmt.Sprint(args...)
	runtime.Goexit()
}

func TestASwitchThatReadsNoBooleanFailsTheTest(t *testing.T) {
	toggle := Switch{Selector: "#toggle", What: "made-up toggle"}
	for attrs, fails := range map[string]bool{
		`{"aria-checked":"true"}`:  false,
		`{"aria-checked":"false"}`: false,
		`{"aria-checked":"mixed"}`: true,
		`{}`:                       true,
	} {
		page := fixedReply(`{"count":1,"matches":[{"attrs":` + attrs + `}]}`)
		failure, after := run(func(r owner.TB) { toggle.Read(r, page) })
		if after == fails || strings.Contains(failure, "aria-checked") != fails {
			t.Errorf("%s: failure %q, went on %v", attrs, failure, after)
		}
	}
}

func TestTheDoorIsNotReadWithoutItsOptIn(t *testing.T) {
	t.Setenv("RK_TEST_OPT_IN", "")
	s := &skipper{}
	returned := false
	done := make(chan struct{})
	go func() {
		defer close(done)
		_, _ = ReadDoor(s, "RK_TEST_OPT_IN", "no-such-service", "test")
		returned = true
	}()
	<-done
	if returned || !strings.Contains(s.skipped, "BLOCKED") || !strings.Contains(s.skipped, "RK_TEST_OPT_IN=1") {
		t.Errorf("went on %v, skipped %q", returned, s.skipped)
	}
}
