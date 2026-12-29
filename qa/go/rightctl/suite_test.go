package rightctl

import (
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

func (j *journey) Failed() bool { return j.failed }

type runs func() int

func (r runs) Run() int { return r() }

func TestASuiteCopiesAndRestoresOnceAndRestartsAfterAFailure(t *testing.T) {
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	folder := t.TempDir()
	log, sent := filepath.Join(folder, "app.log"), filepath.Join(folder, "calls")
	if err := os.WriteFile(log, []byte("start\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	t.Setenv(calls, sent)
	t.Setenv(answer, `{"log":"`+filepath.ToSlash(log)+`","closed":true,"helpers_stopped":true,"restore":{"mode":"snapshot","restore_required":true,"verified":true,"pending":false}}`)
	suite := NewSuite(Config{App: "app", RightCtl: program, AppExe: program, EvidenceRoot: folder})
	one := func(name string, fails bool) (fresh bool, said string) {
		run, done := &journey{TB: t}, make(chan struct{})
		go func() {
			defer close(done)
			var s *Session
			s, fresh = suite.Session(run, name)
			said = s.Log()
			if fails {
				run.Fatal("a failed step")
			}
		}()
		<-done
		for _, end := range slices.Backward(run.atEnd) {
			end()
		}
		return fresh, said
	}
	code := suite.Run(runs(func() int {
		if fresh, _ := one("first", false); !fresh {
			t.Error("the first journey did not start the app")
		}
		if fresh, said := one("second", true); fresh || said != "" {
			t.Errorf("the second journey: started again %v, reads the first one's log %q", fresh, said)
		}
		if fresh, _ := one("third", false); !fresh {
			t.Error("the app was not started again after a failed journey")
		}
		return 0
	}))
	if code != 0 {
		t.Errorf("a restored suite ends with %d", code)
	}
	text, err := os.ReadFile(sent)
	if err != nil {
		t.Fatal(err)
	}
	var verbs []string
	for _, line := range strings.Split(strings.TrimSpace(string(text)), "\n") {
		verbs = append(verbs, strings.Fields(line)[1])
	}
	if want := []string{"open", "restart", "close"}; !slices.Equal(verbs, want) {
		t.Errorf("right-ctl was asked for %v, not %v", verbs, want)
	}
}

func TestASuiteThatIsNotRestoredFailsTheRun(t *testing.T) {
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv(answer, `{"restore":{"verified":false}}`)
	suite := NewSuite(Config{App: "app", RightCtl: program})
	suite.last = &Session{config: suite.config, open: true}
	if code := suite.Run(runs(func() int { return 0 })); code != 1 {
		t.Errorf("a suite that is not restored ends with %d", code)
	}
}
