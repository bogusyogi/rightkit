package rightctl

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
)

func (j *journey) Failed() bool  { return j.failed }
func (j *journey) Skipped() bool { return j.skipped }

type runs func() int

func (r runs) Run() int { return r() }

func TestASuiteOpensAndClosesOnceAndRestartsAfterAFailure(t *testing.T) {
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
	t.Setenv(answer, `{"log":"`+filepath.ToSlash(log)+`","closed":true,"helpers_stopped":true,"restore":{"mode":"isolated","restore_required":false,"pending":false}}`)
	suite := NewSuite(isolated(t, Config{App: "app", RightCtl: program, AppExe: program, EvidenceRoot: folder}))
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
		words := strings.Fields(line)
		verbs = append(verbs, words[slices.Index(words, "qa")+1])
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

func TestRecoveryRequiresFailedJourneyAndLiveOwner(t *testing.T) {
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		name                                               string
		failed, recover, blocked, stopped, owner, recorded bool
	}{
		{"healthy", false, false, false, false, true, true},
		{"recovery", true, true, false, false, true, true},
		{"failed-as-clean", true, false, false, false, true, false},
		{"clean-as-recovered", false, true, false, false, true, false},
		{"blocked", true, true, true, false, true, false},
		{"controller-lost", true, true, false, true, true, false},
		{"wrong-owner", true, true, false, false, false, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			health := `[{"ok":true,"result":{"app":"app","ownerSession":true}}]`
			if !tc.owner {
				health = strings.Replace(health, "Session\":true", "Session\":false", 1)
			}
			t.Setenv(answer, health)
			c := Config{App: "app", RightCtl: exe, AppExe: exe, EvidenceRoot: t.TempDir(), control: &supervision{}}
			c.control.stopped.Store(tc.stopped)
			u := NewSuite(c)
			u.observation = &observation.Session{}
			u.blocked = tc.blocked
			run := &journey{TB: t, failed: tc.failed}
			s := &Session{t: run, config: c, open: true, suite: u}
			u.last = s
			done := make(chan struct{})
			go func() {
				defer close(done)
				if tc.recover {
					s.RecoveryVerified()
				} else {
					s.BaselineVerified()
				}
			}()
			<-done
			if u.baseline != tc.recorded || u.spoiled != (tc.recorded && tc.recover) || run.failed != (tc.failed || !tc.recorded) || len(u.observation.Baselines) != map[bool]int{false: 0, true: 1}[tc.recorded] {
				t.Fatalf("recorded=%v spoiled=%v failed=%v evidence=%v log=%s", u.baseline, u.spoiled, run.failed, u.observation.Baselines, run.said.String())
			}
		})
	}
}

// The record of a managed run: what the tests did, the close, the restore and the reopening each stand alone.
func TestAManagedSuiteRecordsEachFactApart(t *testing.T) {
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	const separate = `{"helpers":2,"open":true,"hidden":true,"pid":41,"closed":true,"helpers_stopped":true,"restore":{"mode":"isolated","restore_required":false,"pending":false}}`
	for name, c := range map[string]struct {
		answer         string
		code           int
		close, restore string
	}{
		"separate":     {separate, 0, "closed", "separate"},
		"not isolated": {strings.Replace(separate, `"isolated"`, `"snapshot"`, 1), 1, "closed", "failed"},
		"not closed":   {strings.Replace(separate, `"pending":false`, `"pending":true`, 1), 1, "failed", "failed"},
	} {
		t.Run(name, func(t *testing.T) {
			folder := t.TempDir()
			t.Setenv(answer, c.answer)
			suite := NewSuite(isolated(t, Config{App: "app", RightCtl: program, AppExe: program, EvidenceRoot: folder, control: &supervision{}}))
			sum, err := observation.Digest(program)
			if err != nil {
				t.Fatal(err)
			}
			suite.observation = &observation.Session{Schema: observation.Schema, App: "app", WorkerPID: 1, Reset: "restart", AppSHA256: sum, HelperSHA256: sum, Profile: suite.config.profile()}
			if suite.observation.Beside, err = observation.Beside(program); err != nil {
				t.Fatal(err)
			}
			one := func(name string, body func(*journey)) *journey {
				run, done := &journey{TB: t}, make(chan struct{})
				go func() {
					defer close(done)
					suite.Session(run, name)
					body(run)
				}()
				<-done
				for _, end := range slices.Backward(run.atEnd) {
					end()
				}
				return run
			}
			passed := one("TestA", func(*journey) { suite.baseline, suite.observation.Baselines = true, []string{"TestA"} })
			skipped := one("TestB", func(run *journey) { run.skipped = true })
			after := one("TestC", func(*journey) { t.Error("a journey ran on data nobody checked") })
			if passed.failed || skipped.failed || !after.failed || !strings.Contains(after.said.String(), "BLOCKED: the previous session") {
				t.Fatalf("pass %v, skip %v, after it %v %q", passed.failed, skipped.failed, after.failed, after.said.String())
			}
			err = suite.Close()
			file := filepath.Join(folder, "session.json")
			err = errors.Join(err, suite.complete(file))
			if (err != nil) != (c.code != 0) {
				t.Fatalf("%v", err)
			}
			got, err := observation.Read(file, "app", "restart", 1, []string{"TestA", "TestB", "TestC"}, []string{"TestA"})
			if err != nil {
				t.Fatal(err)
			}
			// A close that is not complete names no number of ended processes that could be believed, so none is recorded.
			if got.Close != c.close || got.Restore != c.restore || got.Profile != "isolated" || got.HelpersEnded != map[string]int{"closed": 2}[c.close] || !slices.Equal(got.Restarts, []int{41}) {
				t.Fatalf("%+v", got)
			}
		})
	}
}

func TestTheNormalProductIsReopenedOnlyWhereItsDataWasTaken(t *testing.T) {
	works, fails := func(context.Context) error { return nil }, func(context.Context) error { return errors.New("private text") }
	for name, c := range map[string]struct {
		config Config
		want   string
		failed bool
	}{
		"no reopen given": {Config{}, "not-checked", false},
		"reopened":        {Config{Reopen: works}, "opened", false},
		"does not reopen": {Config{Reopen: fails}, "failed", true},
		"isolated":        {isolated(t, Config{Reopen: fails}), "not-required", false},
	} {
		suite := NewSuite(c.config)
		suite.observation = &observation.Session{}
		if err := suite.reopen(); (err != nil) != c.failed || suite.observation.Reopen != c.want {
			t.Errorf("%s: %v, %s", name, err, suite.observation.Reopen)
		}
	}
}

// A journey that closes the session itself and cannot restore ends the batch. No later, better close takes its place.
func TestAFailedCloseIsNeverReplaced(t *testing.T) {
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	const bad = `{"open":true,"hidden":true,"pid":41,"closed":true,"helpers_stopped":true,"restore":{"mode":"isolated","restore_required":false,"pending":true}}`
	t.Setenv(answer, bad)
	folder := t.TempDir()
	suite := NewSuite(isolated(t, Config{App: "app", RightCtl: program, AppExe: program, EvidenceRoot: folder, control: &supervision{}}))
	sum, err := observation.Digest(program)
	if err != nil {
		t.Fatal(err)
	}
	suite.observation = &observation.Session{Schema: observation.Schema, App: "app", WorkerPID: 1, Reset: "verified", AppSHA256: sum, HelperSHA256: sum, Profile: "isolated"}
	if suite.observation.Beside, err = observation.Beside(program); err != nil {
		t.Fatal(err)
	}
	one := func(name string, body func(*Session)) *journey {
		run, done := &journey{TB: t}, make(chan struct{})
		go func() {
			defer close(done)
			s, _ := suite.Session(run, name)
			body(s)
		}()
		<-done
		for _, end := range slices.Backward(run.atEnd) {
			end()
		}
		return run
	}
	first := one("TestA", func(s *Session) {
		suite.baseline, suite.observation.Baselines = true, []string{"TestA"}
		s.Close()
	})
	t.Setenv(answer, strings.Replace(bad, `"pending":true`, `"pending":false`, 1))
	second := one("TestB", func(*Session) { t.Error("a journey ran after a failed restore") })
	file := filepath.Join(folder, "session.json")
	err = errors.Join(suite.Close(), suite.complete(file))
	if !first.failed || !second.failed || err != nil {
		t.Fatalf("first %v, second %v, %v", first.failed, second.failed, err)
	}
	got, err := observation.Read(file, "app", "verified", 1, []string{"TestA", "TestB"}, nil)
	if err != nil || got.Restore != observation.Unsuccessful {
		t.Fatalf("the failed restore is lost: %v %+v", err, got)
	}
}
