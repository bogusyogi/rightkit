package rightctl

// A killed-half test proves that the data comes back after the test program dies with its session open. The test runs
// itself again as a child, which opens a session, changes something and kills itself; the parent closes that session.

import (
	"bytes"
	"encoding/json"
	"errors"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/proc"
)

type killedHalf struct {
	State   json.RawMessage `json:"state,omitempty"`
	Killing bool            `json:"killing"`
}

func writeKilled(t testing.TB, report string, half killedHalf) {
	t.Helper()
	body, err := json.Marshal(half)
	if err == nil {
		err = os.WriteFile(report, body, 0o600)
	}
	if err != nil {
		t.Fatalf("the killed half's report: %v", err)
	}
}

func readKilled(t testing.TB, report string) (killedHalf, bool) {
	t.Helper()
	var half killedHalf
	body, err := os.ReadFile(report)
	if errors.Is(err, fs.ErrNotExist) {
		return half, false
	}
	if err == nil {
		err = json.Unmarshal(body, &half)
	}
	if err != nil {
		t.Fatalf("the killed half's report: %v", err)
	}
	return half, true
}

// StartKilled is the child's first step, before it opens its session: from here on the parent closes that session,
// also one whose open was cut short.
func StartKilled(t testing.TB, report string) {
	t.Helper()
	writeKilled(t, report, killedHalf{})
}

// DieWithSessionOpen hands state to the parent and kills this program as a crash would: no cleanup runs.
func DieWithSessionOpen(t testing.TB, report string, state any) {
	t.Helper()
	body, err := json.Marshal(state)
	if err != nil {
		t.Fatalf("the killed half's state: %v", err)
	}
	writeKilled(t, report, killedHalf{State: body, Killing: true})
	self, err := os.FindProcess(os.Getpid())
	if err == nil {
		err = self.Kill()
	}
	if err != nil {
		t.Fatalf("kill the test program: %v", err)
	}
	time.Sleep(time.Minute)
	t.Fatalf("the test program outlived its own kill")
}

// KilledRun is how RunKilled runs the child.
type KilledRun struct {
	// ReportEnv names the environment variable that gives the child its report file. A program that has it is the child.
	ReportEnv string
	// Env is what else the child's environment gets, as NAME=value.
	Env []string
	// Keep is how much of go test's -timeout the child leaves for closing its session and checking the restore.
	Keep time.Duration
}

// RunKilled runs t again as the child, waits for it to die and closes the session it left open. state receives what
// the child handed to DieWithSessionOpen; a child that did not get that far ends the test. The session is closed also
// when the test ends early, but never one because of which right-ctl refused the child. Of config, App and RightCtl
// are used.
func RunKilled(t *testing.T, config Config, run KilledRun, state any) {
	t.Helper()
	report := filepath.Join(t.TempDir(), "killed.json")
	closed, theirs := false, false
	closeOnce := func() {
		t.Helper()
		half, ran := readKilled(t, report)
		if !closed && !theirs && ran {
			closed = true
			closeLeft(t, config, half.Killing)
		}
	}
	// Also after a failed check: the data goes back whatever happened.
	t.Cleanup(closeOnce)

	theirs = someoneElses(runChild(t, report, run))
	half, _ := readKilled(t, report)
	if !half.Killing {
		t.Fatalf("the killed half did not get as far as its kill")
	}
	if err := json.Unmarshal(half.State, state); err != nil {
		t.Fatalf("the killed half's state: %v", err)
	}
	closeOnce()
}

// runChild runs the child to its death and returns what it printed. It writes to a file, not a pipe: the app it leaves
// running could hold a pipe open and the wait would never end.
func runChild(t *testing.T, report string, run KilledRun) string {
	t.Helper()
	limit := time.Duration(0)
	if end, set := t.Deadline(); set {
		if limit = time.Until(end) - run.Keep; limit <= 0 {
			t.Fatalf("not started: too little is left before go test's deadline; run with a longer -timeout, such as -timeout 90m")
		}
	}
	program, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	output, err := os.Create(report + ".log")
	if err != nil {
		t.Fatal(err)
	}
	defer output.Close()
	cmd := exec.Command(program, "-test.run=^"+t.Name()+"$", "-test.v", "-test.timeout="+limit.String())
	cmd.SysProcAttr = proc.PlainSysProcAttr()
	cmd.Env = append(append(os.Environ(), run.Env...), run.ReportEnv+"="+report)
	cmd.Stdout, cmd.Stderr = output, output
	ended := cmd.Run()
	printed, err := os.ReadFile(output.Name())
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("the killed half ended with %v and printed:\n%s", ended, printed)
	return string(printed)
}

// closeLeft ends the app a killed test program left running and restores its data. A child that failed before its
// kill may have closed its own session: then mustBeOpen is false.
func closeLeft(t testing.TB, config Config, mustBeOpen bool) {
	t.Helper()
	report, err := qa(config, "close", nil, nil)
	switch {
	case err != nil && !mustBeOpen && strings.Contains(err.Error(), "no session is open"):
	case err != nil:
		t.Errorf("NOT RESTORED: close the killed half's session: %v", err)
	case !restored(report):
		t.Errorf("NOT RESTORED: %s", bytes.TrimSpace(report))
	}
}
