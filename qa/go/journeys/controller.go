package journeys

import (
	"bytes"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
)

const cleanupBudget = 6 * time.Minute

// Only the test worker is ours. Its private app has an independent recovery
// guard. Never signal a process group, installer, or other user's application.
func runWorker(cmd *exec.Cmd, transcript *transcript, limit time.Duration, file string, policy Journey) (error, string) {
	managed := file != ""
	cmd.Env = append(cmd.Environ(), observation.FileEnv+"="+file, observation.ResetEnv+"="+policy.Reset, observation.SurfaceEnv+"="+policy.Surface)
	cmd.WaitDelay = 5 * time.Second
	var r, w *os.File
	if managed {
		var err error
		r, w, err = os.Pipe()
		if err != nil {
			return err, "cannot create the controller pipe"
		}
		defer w.Close()
		cmd.Stdin = r
	}
	transcript.progress = make(chan struct{}, 1)
	transcript.cases = make(chan struct{}, 1)
	cmd.Stdout, cmd.Stderr = transcript, transcript
	err := cmd.Start()
	if managed {
		r.Close()
	}
	if err != nil {
		return err, "cannot start the stored program"
	}
	done := make(chan error, 1)
	go func() { done <- cmd.Wait() }()
	total := time.NewTimer(limit)
	idle := time.NewTimer(3 * time.Minute)
	current := time.NewTimer(20 * time.Minute)
	defer total.Stop()
	defer idle.Stop()
	defer current.Stop()
	reason := ""
	stop := func(why string) {
		// What the tests report once their controller is gone is not an outcome.
		transcript.freeze()
		reason = why
	}
	for reason == "" {
		select {
		case err := <-done:
			return err, ""
		case <-transcript.progress:
			idle.Reset(10 * time.Minute)
		case <-transcript.cases:
			current.Reset(20 * time.Minute)
		case <-idle.C:
			stop("program startup or progress deadline expired")
		case <-total.C:
			stop("program deadline expired")
		case <-current.C:
			stop("test case deadline expired")
		}
	}
	if managed {
		w.Close()
		select {
		case err := <-done:
			return err, reason
		case <-time.After(cleanupBudget):
			reason += ", cleanup unconfirmed"
		}
	}
	_ = cmd.Process.Kill()
	return <-done, reason
}

// managed says whether a journey drives the private app through a supervised session. A native journey may; a dev one must.
func managed(j Journey) bool {
	return (j.Surface == "dev" || j.Surface == "native") && (j.Reset == "verified" || j.Reset == "restart")
}

func sessionPath(out string, index int, policy Journey) (string, error) {
	if policy.Surface == "dev" && policy.Reset != "verified" && policy.Reset != "restart" {
		return "", errors.New("a desktop journey requires a managed session")
	}
	if policy.Reset == "" || policy.Reset == "read-only" {
		return "", nil
	}
	if !managed(policy) {
		return "", errors.New("a managed reset requires a dev session")
	}
	return filepath.Abs(filepath.Join(out, fmt.Sprintf("session-%03d.json", index)))
}

// The channel carries activity only. A complete event stream still has to
// reconcile before the run can pass.
func (t *transcript) activity(p []byte) {
	select {
	case t.progress <- struct{}{}:
	default:
	}
	if bytes.Contains(p, []byte("\x16=== RUN   ")) {
		select {
		case t.cases <- struct{}{}:
		default:
		}
	}
}
