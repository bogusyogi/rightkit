package rightctl

import (
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"testing"
)

type stopper struct {
	testing.TB
	failure string
}

func (s *stopper) Helper() {}
func (s *stopper) Errorf(format string, args ...any) {
	s.failure = fmt.Sprintf(format, args...)
}
func (s *stopper) Fatalf(format string, args ...any) {
	s.Errorf(format, args...)
	runtime.Goexit()
}

type noData struct{}

func (noData) Changed(noData) []string { return nil }

type revision int

func (r revision) Changed(now revision) []string {
	if r == now {
		return nil
	}
	return []string{"the revision"}
}

// The parent path for real: this program runs itself again as the child, which kills itself, and plays the right-ctl
// that closes the session left open.
func TestAKilledRestoreRunsTheChildClosesItsSessionAndChecks(t *testing.T) {
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	orders := filepath.Join(t.TempDir(), "calls")
	t.Setenv(calls, orders)
	t.Setenv(answer, `{"closed":true,"helpers_stopped":true,"restore":{"mode":"snapshot","restore_required":true,"verified":true,"pending":false}}`)
	t.Setenv("RK_TEST_KILL", "1")
	reads := 0
	var checked []bool
	KilledRestore[bool, noData]{
		OptIn: "RK_TEST_KILL",
		Why:   "this test kills a copy of itself",
		// The child runs this test; it does not play right-ctl.
		Run: KilledRun{ReportEnv: "RK_TEST_KILLED_REPORT", Env: []string{answer + "=", calls + "="}},
		Arm: func() (Config, func() (noData, error)) {
			return Config{App: "app", RightCtl: program}, func() (noData, error) {
				reads++
				return noData{}, nil
			}
		},
		Change: func() (bool, bool) { return true, false },
		Check:  func(was bool) { checked = append(checked, was) },
	}.Test(t)
	if reads != 2 || !slices.Equal(checked, []bool{true}) {
		t.Errorf("the data was read %d times and the state checked with %v", reads, checked)
	}
	said, err := os.ReadFile(orders)
	if err != nil || strings.TrimSpace(string(said)) != "qa close --app app" {
		t.Errorf("right-ctl was told %q, %v", said, err)
	}
}

func TestDataThatDidNotComeBackFailsAKilledRestore(t *testing.T) {
	for now, want := range map[revision]string{1: "", 2: "not as it was before the kill"} {
		checked := false
		journey := KilledRestore[bool, revision]{Check: func(bool) { checked = true }}
		s := &stopper{}
		journey.judge(s, true, 1, func() revision { return now })
		if !checked || (want == "") != (s.failure == "") || !strings.Contains(s.failure, want) {
			t.Errorf("revision %d: checked %v, failure %q", now, checked, s.failure)
		}
	}
}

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

func TestOwnershipRefusalSplitAcrossWrites(t *testing.T) {
	var notice ownershipNotice
	for _, text := range []string{strings.Repeat("private", 4000), "another qa op", "en", strings.Repeat("other output", 300)} {
		n, err := notice.Write([]byte(text))
		if err != nil || n != len(text) {
			t.Fatal("child output not drained")
		}
	}
	if !notice.other || len(notice.tail) > 32 {
		t.Fatal("lost ownership decision or retained output")
	}
}
