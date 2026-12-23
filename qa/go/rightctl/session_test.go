package rightctl

import (
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"testing"
	"time"
)

// This program also plays right-ctl: started with answer set, it prints that and ends.
const answer = "RIGHTCTL_TEST_ANSWER"

func TestMain(m *testing.M) {
	if reply := os.Getenv(answer); reply != "" {
		fmt.Println(reply)
		os.Exit(0)
	}
	os.Exit(m.Run())
}

// journey records how a journey ended instead of ending this test.
type journey struct {
	testing.TB
	failure string
}

func (j *journey) Helper() {}

func (j *journey) Fatal(args ...any) {
	j.failure = fmt.Sprint(args...)
	runtime.Goexit()
}

func (j *journey) Fatalf(format string, args ...any) {
	j.Fatal(fmt.Sprintf(format, args...))
}

// failureOf runs steps as a journey whose every right-ctl order gets reply.
func failureOf(t *testing.T, reply string, steps func(*Session)) string {
	t.Helper()
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv(answer, reply)
	run := &journey{TB: t}
	session := &Session{t: run, config: Config{App: "app", RightCtl: program}, evidence: t.TempDir()}
	done := make(chan struct{})
	go func() {
		defer close(done)
		steps(session)
	}()
	<-done
	return run.failure
}

func TestAWaitThatNeverComesTrueFailsTheJourney(t *testing.T) {
	picture := filepath.Join(t.TempDir(), "window.png")
	if err := os.WriteFile(picture, []byte("picture"), 0o600); err != nil {
		t.Fatal(err)
	}
	waits := map[string]func(*Session){
		"Wait":      func(s *Session) { s.Wait("#never", "visible", time.Millisecond) },
		"WaitValue": func(s *Session) { s.WaitValue("#never", "text", time.Millisecond) },
		"WaitFor":   func(s *Session) { s.WaitFor(map[string]any{"selector": "#never"}, time.Millisecond) },
		"Click":     func(s *Session) { s.Click("#never") },
		"TypeInto":  func(s *Session) { s.TypeInto("#never", "text") },
	}
	never := map[string]string{
		"timed out": fmt.Sprintf(`[{"ok":true,"result":{"matched":false,"path":%q}}]`, picture),
		"no answer": fmt.Sprintf(`[{"ok":true,"result":{"path":%q}}]`, picture),
		"refused":   `[{"ok":false,"error":{"message":"no such element"}}]`,
	}
	for name, wait := range waits {
		for why, reply := range never {
			t.Run(name+"/"+why, func(t *testing.T) {
				if failureOf(t, reply, wait) == "" {
					t.Fatal("the journey went on")
				}
			})
		}
		t.Run(name+"/came true", func(t *testing.T) {
			if failure := failureOf(t, `[{"ok":true,"result":{"matched":true}}]`, wait); failure != "" {
				t.Fatal(failure)
			}
		})
	}
}
