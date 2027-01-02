package rightctl

import (
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
)

// This program also plays right-ctl: started with one of these set, it prints that and ends, well or badly.
const (
	answer  = "RIGHTCTL_TEST_ANSWER"
	failure = "RIGHTCTL_TEST_FAILURE"
	// calls names the file that gets one line of arguments for each start.
	calls = "RIGHTCTL_TEST_CALLS"
)

func TestMain(m *testing.M) {
	if path := os.Getenv(calls); path != "" {
		file, err := os.OpenFile(path, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o600)
		if err != nil {
			panic(err)
		}
		fmt.Fprintln(file, strings.Join(os.Args[1:], " "))
		if err := file.Close(); err != nil {
			panic(err)
		}
	}
	if reply := os.Getenv(answer); reply != "" {
		fmt.Println(reply)
		// The real right-ctl exits with a failure when a step failed.
		if strings.Contains(reply, `"ok":false`) {
			os.Exit(1)
		}
		os.Exit(0)
	}
	if reply := os.Getenv(failure); reply != "" {
		fmt.Fprintln(os.Stderr, reply)
		os.Exit(1)
	}
	os.Exit(m.Run())
}

// journey keeps what a journey says and how it ended, instead of ending this test.
type journey struct {
	testing.TB
	said            strings.Builder
	failed, skipped bool
	atEnd           []func()
}

func (j *journey) Helper() {}

func (j *journey) Cleanup(end func()) { j.atEnd = append(j.atEnd, end) }

func (j *journey) Logf(format string, args ...any) {
	fmt.Fprintf(&j.said, format+"\n", args...)
}

func (j *journey) Errorf(format string, args ...any) {
	j.failed = true
	j.Logf(format, args...)
}

func (j *journey) Fatal(args ...any) {
	j.Errorf("%s", fmt.Sprint(args...))
	runtime.Goexit()
}

func (j *journey) Fatalf(format string, args ...any) {
	j.Fatal(fmt.Sprintf(format, args...))
}

// play runs steps as a journey whose every right-ctl order gets reply, through the variable how. It
// returns the journey and its evidence folder.
func play(t *testing.T, how, reply string, steps func(*Session)) (*journey, string) {
	t.Helper()
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv(how, reply)
	run, evidence := &journey{TB: t}, t.TempDir()
	session := &Session{t: run, config: Config{App: "app", RightCtl: program}, evidence: evidence}
	done := make(chan struct{})
	go func() {
		defer close(done)
		steps(session)
	}()
	<-done
	return run, evidence
}

// neverTrue is right-ctl's answer to a wait that times out; its picture is a real file.
func neverTrue(t *testing.T, last string) string {
	t.Helper()
	picture := filepath.Join(t.TempDir(), "window.png")
	if err := os.WriteFile(picture, []byte("picture"), 0o600); err != nil {
		t.Fatal(err)
	}
	return fmt.Sprintf(`[{"ok":true,"result":{"matched":false,"last":%q,"path":%q}}]`, last, picture)
}

func TestAWaitThatNeverComesTrueFailsTheJourney(t *testing.T) {
	waits := map[string]func(*Session){
		"Wait":      func(s *Session) { s.Wait("#never", "visible", time.Millisecond) },
		"WaitValue": func(s *Session) { s.WaitValue("#never", "text", time.Millisecond) },
		"WaitFor":   func(s *Session) { s.WaitFor(map[string]any{"selector": "#never"}, time.Millisecond) },
		"Click":     func(s *Session) { s.Click("#never") },
		"TypeInto":  func(s *Session) { s.TypeInto("#never", "text") },
	}
	never := map[string]string{
		"timed out": neverTrue(t, ""),
		"no answer": strings.Replace(neverTrue(t, ""), `"matched":false,`, "", 1),
		"refused":   `[{"ok":false,"error":{"code":"not_found"}}]`,
		"twice":     `[{"ok":true,"result":{"matched":true}},{"ok":true,"result":{"matched":true}}]`,
	}
	for name, wait := range waits {
		for why, reply := range never {
			t.Run(name+"/"+why, func(t *testing.T) {
				run, _ := play(t, answer, reply, wait)
				if !run.failed || !strings.Contains(run.said.String(), "#never") {
					t.Fatalf("failed: %t, said: %s", run.failed, &run.said)
				}
			})
		}
		t.Run(name+"/came true", func(t *testing.T) {
			if run, _ := play(t, answer, `[{"ok":true,"result":{"matched":true}}]`, wait); run.failed {
				t.Fatal(&run.said)
			}
		})
	}
}

func TestARefusedOrderKeepsTheDoorsCodeAndMessage(t *testing.T) {
	const reply = `[{"ok":false,"error":{"code":"backend_error","message":"eval: request_not_allowed: no such order"}}]`
	var accepted bool
	var refusal, message string
	var err error
	play(t, answer, reply, func(s *Session) { accepted, refusal, message, err = s.Refusal("eval", nil) })
	if err != nil || accepted || refusal != "request_not_allowed" || message != "eval: request_not_allowed: no such order" {
		t.Fatalf("accepted %t, refusal %q, message %q, error %v", accepted, refusal, message, err)
	}
}

func TestOnlyARefusedStepExplainsAFailedRightCtl(t *testing.T) {
	for printed, want := range map[string]bool{`[{"ok":false,"error":{"code":"x"}}]`: true, `[{"ok":true},{"ok":false}]`: true, `[{"ok":true}]`: false,
		`[]`: false, `[{"error":"x"}]`: false, `{"error":{"code":"failed"}}`: false, ``: false} {
		if got := refusedStep([]byte(printed)); got != want {
			t.Errorf("%q: %v", printed, got)
		}
	}
}

func TestNoErrorShowsTypedTextOrAnAnswer(t *testing.T) {
	const marker = "correct-horse-battery"
	answers := map[string][2]string{
		"timed out":        {answer, neverTrue(t, marker)},
		"refused":          {answer, `[{"ok":false,"error":{"code":"bad_params","message":"` + marker + `"}}]`},
		"refused, no code": {answer, `[{"ok":false,"error":"` + marker + `"}]`},
		"odd code":         {answer, `[{"ok":false,"error":{"code":"no ` + marker + `"}}]`},
		"not replies":      {answer, `"` + marker + `"`},
		"two replies":      {answer, `[{"ok":true,"result":"` + marker + `"},{"ok":true}]`},
		"odd result":       {answer, `[{"ok":true,"result":"` + marker + `"}]`},
		"not JSON":         {answer, marker},
		"failed":           {failure, `{"error":{"code":"timeout","message":"` + marker + `"}}`},
		"crashed":          {failure, "panicked at " + marker},
	}
	orders := map[string]func(*Session){
		"WaitValue": func(s *Session) { s.WaitValue("#field", marker, time.Millisecond) },
		"WaitFor": func(s *Session) {
			s.WaitFor(map[string]any{
				"anyOf": []map[string]any{{"selector": "#field", "equals": marker}, {"text": marker}},
				"state": "value",
			}, time.Millisecond)
		},
		"Do": func(s *Session) {
			var reply struct{ Matched bool }
			s.order("key", map[string]any{"selector": "#field", "key": marker, "keys": []string{marker}}, &reply)
			if !reply.Matched {
				s.t.Fatal("#field: not matched")
			}
		},
		"legible error": func(s *Session) {
			if _, err := s.Do("type", map[string]any{"selector": "#field", "text": marker}); err != nil {
				s.t.Fatal(err)
			}
			s.t.Fatal("#field: the order went through")
		},
	}
	for why, reply := range answers {
		for name, order := range orders {
			t.Run(why+"/"+name, func(t *testing.T) {
				run, _ := play(t, reply[0], reply[1], order)
				said := run.said.String()
				if !run.failed || strings.Contains(said, marker) || !strings.Contains(said, "#field") {
					t.Fatalf("failed: %t, said: %s", run.failed, said)
				}
			})
		}
	}
	t.Run("ClickText", func(t *testing.T) {
		run, _ := play(t, answer, answers["refused"][1], func(s *Session) { s.ClickText(marker) })
		if said := run.said.String(); !run.failed || strings.Contains(said, marker) || !strings.Contains(said, "bad_params") {
			t.Fatalf("failed: %t, said: %s", run.failed, said)
		}
	})
}

func TestATimedOutWaitLeavesNoPictureWhileItIsOff(t *testing.T) {
	for _, on := range []bool{true, false} {
		run, evidence := play(t, answer, neverTrue(t, ""), func(s *Session) {
			s.PictureOnTimeout(on)
			s.Wait("#never", "visible", time.Millisecond)
		})
		pictures, err := os.ReadDir(evidence)
		if err != nil {
			t.Fatal(err)
		}
		if !run.failed || (len(pictures) == 1) != on {
			t.Fatalf("picture on: %t, failed: %t, files: %v", on, run.failed, pictures)
		}
	}
}

func TestOnlyAVerifiedRestoreIsAGoodClose(t *testing.T) {
	for name, end := range map[string]struct {
		how, reply string
		says       string
	}{
		"verified":     {answer, `{"closed":true,"helpers_stopped":true,"restore":{"mode":"snapshot","restore_required":true,"verified":true,"pending":false}}`, "closed: "},
		"not verified": {answer, `{"restore":{"verified":false}}`, "NOT RESTORED: "},
		"no word":      {answer, `{}`, "NOT RESTORED: "},
		"not JSON":     {answer, "restored", "NOT RESTORED: "},
		"failed":       {failure, "no session is open", "NOT RESTORED: "},
		"refused": {failure, `{"error":{"code":"failed","message":"the restore is not verified: {\"error\":\"still running: app\"}"}}`,
			"NOT RESTORED: "},
		"helpers left": {failure, `{"error":{"code":"failed","message":"the restore is verified, but processes the dev app started ` +
			`are still running: helper (12), worker (13); end them, then close again"}}`,
			"restored, but still running: helper (12), worker (13); "},
	} {
		t.Run(name, func(t *testing.T) {
			run, _ := play(t, end.how, end.reply, func(s *Session) { s.Close() })
			if run.failed != (name != "verified") || !strings.HasPrefix(run.said.String(), end.says) {
				t.Fatalf("failed: %t, said: %s", run.failed, &run.said)
			}
		})
	}
}

func TestTheEndClosesWhatWasOpenedAndNothingElse(t *testing.T) {
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	const opened, closed = "qa open --app app --exe ", "qa close --app app\n"
	for name, open := range map[string]struct {
		how, reply string
		closes     int
	}{
		"opened":            {answer, `{"closed":true,"helpers_stopped":true,"restore":{"mode":"isolated","restore_required":false,"pending":false}}`, 1},
		"failed half way":   {failure, "the app did not start", 1},
		"of someone else":   {failure, "a session is already recorded", 0},
		"another one opens": {failure, "another qa open is at work", 0},
	} {
		t.Run(name, func(t *testing.T) {
			log := filepath.Join(t.TempDir(), "calls")
			t.Setenv(calls, log)
			t.Setenv(open.how, open.reply)
			run := &journey{TB: t}
			config := isolated(t, Config{App: "app", RightCtl: program, AppExe: program, EvidenceRoot: t.TempDir()})
			done := make(chan struct{})
			go func() {
				defer close(done)
				Open(run, config, "journey")
			}()
			<-done
			if run.failed != (open.how == failure) {
				t.Fatalf("failed: %t, said: %s", run.failed, &run.said)
			}
			for _, end := range run.atEnd {
				end()
			}
			made, err := os.ReadFile(log)
			if err != nil {
				t.Fatal(err)
			}
			if !strings.Contains(string(made), opened) || strings.Count(string(made), closed) != open.closes {
				t.Fatalf("right-ctl was started with: %s", made)
			}
		})
	}
}

func TestLogIsTheFileThatOpenNamed(t *testing.T) {
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	log := filepath.Join(t.TempDir(), "app.log")
	if err := os.WriteFile(log, []byte("started\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	for reply, want := range map[string]string{
		fmt.Sprintf(`{"open":true,"log":%q}`, log): "started\n",
		`{"open":true}`: "",
	} {
		t.Setenv(answer, reply)
		run := &journey{TB: t}
		config := isolated(t, Config{App: "app", RightCtl: program, AppExe: program, EvidenceRoot: t.TempDir()})
		got, done := "", make(chan struct{})
		go func() {
			defer close(done)
			got = Open(run, config, "journey").Log()
		}()
		<-done
		if got != want || run.failed != (want == "") {
			t.Errorf("Log() after %s: %q, failed: %t, said: %s", reply, got, run.failed, &run.said)
		}
	}
}

func TestAnIsolationClaimCannotPretendToHaveRestoredOwnerData(t *testing.T) {
	for _, reply := range []string{
		`{"restore":{"verified":true,"restored":"nothing: this copy has its own data folder and key store"}}`,
		`{"restore":{"verified":true,"mode":"isolated","owner_unchanged":false}}`,
		`{"restore":{"verified":true,"mode":"snapshot","pending":true}}`,
		`{"restore":{"verified":true,"mode":"unknown"}}`,
		`{"restore":{"verified":false,"verified":true}}`,
	} {
		if restored([]byte(reply)) {
			t.Errorf("accepted an unproved close: %s", reply)
		}
	}
}

// The close says that the two folders are separate. It never says that the owner's data is unchanged.
func TestAnIsolatedCloseClaimsOnlySeparateFolders(t *testing.T) {
	root := t.TempDir()
	scratch := filepath.Join(root, "scratch")
	if err := os.Mkdir(scratch, 0o700); err != nil {
		t.Fatal(err)
	}
	policy := &Isolation{OwnerRoots: []string{t.TempDir()}, ScratchRoots: []string{scratch}}
	before, err := policy.separate()
	if err != nil {
		t.Fatal(err)
	}
	reply := []byte(`{"closed":true,"helpers_stopped":true,"restore":{"mode":"isolated","restore_required":false,"pending":false}}`)
	s := Session{config: Config{Isolation: policy}, scratch: before}
	if err := s.verifyClose(reply); err != nil || s.closeState != "closed" || s.restoreState != "separate" {
		t.Fatalf("a separate session: %v, %s, %s", err, s.closeState, s.restoreState)
	}
	if err := (&Session{config: Config{Isolation: policy}}).verifyClose(reply); err == nil {
		t.Fatal("a session that never proved its folder was accepted")
	}
	if err := os.Remove(scratch); err != nil {
		t.Fatal(err)
	}
	if err := s.verifyClose(reply); err == nil {
		t.Fatal("a private folder that is gone was accepted")
	}
	if restored(reply) {
		t.Fatal("isolation counted as snapshot recovery")
	}
}

func TestMissingHelperOrPendingRecoveryIsNeverTerminal(t *testing.T) {
	const good = `{"closed":true,"helpers_stopped":true,"restore":{"mode":"snapshot","restore_required":true,"verified":true,"pending":false}}`
	if !restored([]byte(good)) {
		t.Fatal("complete typed close refused")
	}
	for _, update := range [][2]string{{"pending\":false", "pending\":true"}, {"helpers_stopped\":true", "helpers_stopped\":false"}, {"verified\":true", "verified\":false,\"verified\":true"}, {"mode\":\"snapshot", "mode\":\"isolated"}, {"restore_required\":true", "restore_required\":false"}} {
		if restored([]byte(strings.Replace(good, update[0], update[1], 1))) {
			t.Errorf("invalid terminal event accepted for %s", update[0])
		}
	}
}
