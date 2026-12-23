package appdriver

import (
	"encoding/json"
	"errors"
	"fmt"
	"runtime"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/owner"
)

type recorder struct{ failure string }

func (r *recorder) Helper()             {}
func (r *recorder) Logf(string, ...any) {}
func (r *recorder) Failed() bool        { return r.failure != "" }

func (r *recorder) Errorf(format string, args ...any) {
	r.failure = fmt.Sprintf(format, args...)
}

func (r *recorder) Fatalf(format string, args ...any) {
	r.Errorf(format, args...)
	runtime.Goexit()
}

// run returns what the recorder was told and whether helper returned to its caller.
func run(helper func(t owner.TB)) (string, bool) {
	r := &recorder{}
	done := make(chan struct{})
	after := false
	go func() {
		defer close(done)
		helper(r)
		after = true
	}()
	<-done
	return r.failure, after
}

func TestMustAndCheckFailTheTest(t *testing.T) {
	for name, helper := range map[string]func(owner.TB){
		"Must":  func(r owner.TB) { Must(r, 1, errors.New("broken")) },
		"Check": func(r owner.TB) { Check(r, errors.New("broken")) },
	} {
		if failure, after := run(helper); failure != "broken" || after {
			t.Fatalf("%s: failure %q, went on %v", name, failure, after)
		}
	}
	failure, after := run(func(r owner.TB) {
		Check(r, nil)
		if Must(r, 7, nil) != 7 {
			r.Fatalf("Must lost its value")
		}
	})
	if failure != "" || !after {
		t.Fatalf("a step without an error: failure %q, went on %v", failure, after)
	}
}

func failed(wait func(owner.TB)) bool {
	failure, after := run(wait)
	return failure != "" || !after
}

func TestBodyWaitsEndAsThePageSays(t *testing.T) {
	read := func(Doer) (string, error) { return "Ready To Go", nil }
	unreadable := func(Doer) (string, error) { return "", errors.New("no page") }
	const short = 200 * time.Millisecond
	if failed(func(r owner.TB) { WaitBodyHas(r, nil, read, "ready to go", short) }) ||
		failed(func(r owner.TB) { WaitBodyLacks(r, nil, read, "gone", short) }) {
		t.Fatal("a true condition did not end well")
	}
	for name, wait := range map[string]func(owner.TB){
		"missing text":           func(r owner.TB) { WaitBodyHas(r, nil, read, "absent", short) },
		"text that stays":        func(r owner.TB) { WaitBodyLacks(r, nil, read, "ready", short) },
		"unreadable page, shows": func(r owner.TB) { WaitBodyHas(r, nil, unreadable, "ready", short) },
		"unreadable page, lacks": func(r owner.TB) { WaitBodyLacks(r, nil, unreadable, "ready", short) },
	} {
		if !failed(wait) {
			t.Fatalf("%s: the wait passed", name)
		}
	}
}

// answer is a dev entry whose wait orders end as matched says.
type answer struct{ matched bool }

func (a answer) Do(method string, _ map[string]any) (json.RawMessage, error) {
	if method != "wait" {
		return nil, errors.New("unexpected order " + method)
	}
	return json.Marshal(map[string]bool{"matched": a.matched})
}

func TestAWaitThatNeverMatchesIsAnError(t *testing.T) {
	const short = 100 * time.Millisecond
	if err := waitPresent(answer{true}, "body", short); err != nil {
		t.Fatalf("a matched wait: %v", err)
	}
	if waitPresent(answer{false}, "body", short) == nil || waitAbsent(answer{false}, "body", short) == nil {
		t.Fatal("a wait that never matched passed")
	}
}
