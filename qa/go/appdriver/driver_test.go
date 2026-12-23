package appdriver

import (
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/owner"
)

func TestWaitUntilEndsOnDoneOrNamesTheLastProbeError(t *testing.T) {
	calls := 0
	if err := WaitUntil("value", 5*time.Second, func() (bool, error) { calls++; return calls == 2, nil }); err != nil {
		t.Fatal(err)
	}
	err := WaitUntil("thing", 0, func() (bool, error) { return false, errors.New("not yet") })
	if err == nil || !strings.HasPrefix(err.Error(), "thing: timed out") || !strings.HasSuffix(err.Error(), "last: not yet") {
		t.Fatal(err)
	}
}

func TestMustNamesTheStep(t *testing.T) {
	if Must("open", nil) != nil {
		t.Fatal("nil did not stay nil")
	}
	if got := Must("open", errors.New("no")).Error(); got != "open: no" {
		t.Fatal(got)
	}
}

func TestOnlyAnOwnerSessionOfTheLaunchedAppAndAFullStopPass(t *testing.T) {
	if healthy(owner.Health{App: "a", OwnerSession: true}, "a") != nil {
		t.Fatal("a healthy door was refused")
	}
	if healthy(owner.Health{App: "a"}, "a") == nil || healthy(owner.Health{App: "b", OwnerSession: true}, "a") == nil {
		t.Fatal("an unhealthy door passed")
	}
	if stopped(owner.QuitReport{ProcessGone: true, EndpointClosed: true}) != nil {
		t.Fatal("a full stop was refused")
	}
	if stopped(owner.QuitReport{ProcessGone: true}) == nil || stopped(owner.QuitReport{EndpointClosed: true}) == nil {
		t.Fatal("a partial stop passed")
	}
}
