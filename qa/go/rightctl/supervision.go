package rightctl

import (
	"errors"
	"fmt"
	"io"
	"maps"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"sync"
	"sync/atomic"

	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
)

// The runner keeps the write end open while this worker may use the app.
// Controller death and timeout both close the pipe. Never kill the app's
// recovery guard. Ask the same session owner to close its own app.
type supervision struct {
	stopped atomic.Bool
	mu      sync.Mutex
	owned   bool
}

func (c *supervision) disconnect(config Config) {
	c.stopped.Store(true)
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.owned {
		c.owned = false
		if _, err := qa(config, "close", nil, nil); err != nil {
			fmt.Fprintln(os.Stderr, "session cleanup could not be confirmed after controller loss")
		}
	}
}

// approved reports whether the runner named sum, or code, the digest of a Mac program without its signature, in variable env.
func approved(env, sum, code string) bool {
	given := strings.Split(os.Getenv(env), ",")
	return sum != "" && slices.Contains(given, sum) || code != "" && slices.Contains(given, code)
}

func (u *Suite) supervise(file string) error {
	reset := os.Getenv(observation.ResetEnv)
	if !filepath.IsAbs(file) || (reset != "verified" && reset != "restart") || u.config.Visible && os.Getenv(observation.SurfaceEnv) != "native" {
		return errors.New("invalid managed session settings")
	}
	if _, err := os.Lstat(file); !os.IsNotExist(err) {
		return errors.New("session evidence path already exists or cannot be checked")
	}
	if err := u.config.admit(); err != nil {
		return err
	}
	app, err := observation.Digest(u.config.AppExe)
	if err != nil {
		return errors.New("cannot identify the private app")
	}
	helper, err := observation.Digest(u.config.RightCtl)
	if err != nil {
		return errors.New("cannot identify right-ctl")
	}
	u.observation = &observation.Session{Schema: observation.Schema, App: u.config.App, WorkerPID: os.Getpid(), Reset: reset, AppSHA256: app, HelperSHA256: helper, Profile: u.config.profile()}
	if u.observation.Beside, err = observation.Beside(u.config.AppExe); err != nil {
		return errors.New("cannot identify the programs beside the private app")
	}
	if runtime.GOOS == "darwin" {
		// A signature added after the build changes only app_sha256. An app this cannot read must match Gate's file exactly.
		u.observation.AppCodeSHA256, _ = observation.CodeDigest(u.config.AppExe)
		u.observation.HelperCodeSHA256, _ = observation.CodeDigest(u.config.RightCtl)
	}
	// The runner names the files that Gate stored. Nothing else is started, and no name means no start.
	if !approved(observation.AppEnv, app, u.observation.AppCodeSHA256) {
		return errors.New("the private app is not the file that Gate stored")
	}
	if !approved(observation.HelperEnv, helper, u.observation.HelperCodeSHA256) {
		return errors.New("right-ctl is not the file that Gate stored")
	}
	controller := &supervision{}
	u.config.control = controller
	go func(config Config) {
		_, _ = io.Copy(io.Discard, os.Stdin)
		controller.disconnect(config)
		os.Exit(1)
	}(u.config)
	return nil
}

// BaselineVerified records the successful end of the caller's reset and
// readback. The reset stays with the app-specific tester. Never call this
// before checking the baseline. A skipped or failed reset cannot be reused.
func (s *Session) BaselineVerified() {
	if s.suite == nil || s.suite.observation == nil {
		return
	}
	s.t.Helper()
	s.recordBaseline(false)
}

// RecoveryVerified records an independent successful reset and readback after
// a failed journey. Call only after all recovery assertions succeed. It never
// changes the failed result. The next case must launch a fresh app process.
func (s *Session) RecoveryVerified() {
	s.t.Helper()
	s.recordBaseline(true)
}

func (s *Session) recordBaseline(recovery bool) {
	s.t.Helper()
	u := s.suite
	if u == nil || u.observation == nil || u.last != s || !s.open || u.blocked || u.baseline ||
		s.t.Failed() != recovery || s.t.Skipped() || u.config.control == nil || u.config.control.stopped.Load() {
		s.t.Fatal("baseline requires the current live managed session and matching journey outcome")
	}
	s.RequireHealth()
	test, _, _ := strings.Cut(s.t.Name(), "/")
	u.observation.Baselines = append(u.observation.Baselines, test)
	u.baseline = true
	u.spoiled = u.spoiled || recovery
}

func (u *Suite) complete(file string) error {
	if u.last == nil || u.last.closeState == "" || u.config.control.stopped.Load() {
		return errors.New("missing managed session or cleanup")
	}
	a := u.observation
	app, err := observation.Digest(u.config.AppExe)
	if err != nil || app != a.AppSHA256 {
		return errors.New("private app changed during the session")
	}
	helper, err := observation.Digest(u.config.RightCtl)
	if err != nil || helper != a.HelperSHA256 {
		return errors.New("right-ctl changed during the session")
	}
	beside, err := observation.Beside(u.config.AppExe)
	if err != nil || !maps.Equal(beside, a.Beside) {
		return errors.New("a program beside the private app changed during the session")
	}
	a.HelpersEnded = u.last.helpers
	a.Close, a.Restore, a.Phases.CloseMS = u.last.closeState, u.last.restoreState, u.last.closeTook.Milliseconds()
	// The product is never started on data whose restore is unknown.
	a.Reopen = observation.NotChecked
	var reopened error
	if a.Unqualified() == "" {
		reopened = u.reopen()
	}
	return errors.Join(reopened, a.Write(file))
}
