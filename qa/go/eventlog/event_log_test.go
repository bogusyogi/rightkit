package eventlog

import (
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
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

func failureOf(run func(*recorder)) string {
	r := &recorder{}
	done := make(chan struct{})
	go func() {
		defer close(done)
		run(r)
	}()
	<-done
	return r.failure
}

func TestWaitForAnyFailsWhenNoLineArrivesAndReturnsWhenOneDoes(t *testing.T) {
	path := filepath.Join(t.TempDir(), "events.jsonl")
	if err := os.WriteFile(path, []byte("one\ntwo\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	if got := WaitForAny(t, path, "two", time.Second, 4, []string{"absent", "two"}); got != "two\n" {
		t.Fatalf("got %q", got)
	}
	message := failureOf(func(r *recorder) {
		// "one" is before the offset, so it must not count.
		WaitForAny(r, path, "one again", 200*time.Millisecond, 4, []string{"one"})
	})
	if !strings.HasPrefix(message, "one again: timed out") {
		t.Fatalf("got %q", message)
	}
}
