// Package rightctl is a tester's session on an app through `right-ctl qa`. It only looks and acts as a
// person would: it reads what the page shows, clicks, types, waits and takes screenshots. The caller
// names the app, the right-ctl program, the app executable and the evidence folder; every selector,
// word and journey comes from the caller.
//
// Open launches the app with `right-ctl qa open --exe`. Close, or the end of the test, closes it with
// `right-ctl qa close`, which puts the owner's data back; a restore that is not verified fails the test.
//
// A journey may type a password or read a private page. So an error about an order names the order, its
// selector and the few values in harmless, never what was typed, compared with or answered.
// The journey controller reserves cleanup time separately from the test deadline.
package rightctl

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"maps"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/eventlog"
	"github.com/bogusyogi/rightkit/qa/go/internal/observation"
	"github.com/bogusyogi/rightkit/qa/go/internal/ownerpath"
	"github.com/bogusyogi/rightkit/qa/go/proc"
)

// Config is what a session needs from its caller. Every path must be absolute and must exist.
type Config struct {
	// SuiteRoot is the absolute private suite directory for every controller call.
	// Isolated runs require it under a declared scratch root. Snapshot runs may
	// leave it empty and must still prove restoration.
	SuiteRoot string
	// Isolation names independently checked owner and scratch roots. Without it a session is refused: it would copy the owner's data.
	Isolation *Isolation
	control   *supervision

	// App is the app's id for `right-ctl qa --app`.
	App string
	// RightCtl is the right-ctl executable.
	RightCtl string
	// AppExe is the app executable that `right-ctl qa open --exe` launches.
	AppExe string
	// EvidenceRoot receives one sub-folder per journey, holding its screenshots.
	EvidenceRoot string
	// Window is the label of the app's page that orders address. Set it for an app that makes its window at run time: with
	// no window declared the dev entry looks for "main". An order that names its own window keeps it.
	Window string
	// Visible shows the app's window. Without it the app runs hidden.
	Visible bool
	// PrivateSelectors keeps the selector of a failed order, a WaitFor or Click among them, out of its error, for a
	// caller whose selectors can hold the user's words. Journey helpers that wait on what was read (See, Gone, Holds
	// and the like) name the selector they were given, so such a selector goes to none of them.
	PrivateSelectors bool
	// Never names what no order and no command of the journey may use, such as a control or a command that changes a key
	// the session cannot restore. It is refused before it is sent. A click by coordinates names nothing and is not caught.
	Never []string
	// EventLog is the app's append-only event log. Open reads its length before the app starts, for Session.EventLog.
	EventLog string
	// CloseMargin, when set, closes the session this long before go test's -timeout would end the program, which closes
	// nothing.
	CloseMargin time.Duration
	// Reopen starts the normal product on its restored data, reads something back that only that data can give, and quits it.
	// A Suite under qa-journeys calls it after a verified restore, never for an isolated session. Without it the receipt says
	// not-checked.
	Reopen func(context.Context) error
}

// Session is one tester session. A failed step ends the test.
type Session struct {
	bound                    []binding // the scratch roots at the launch
	closeState, restoreState string
	closeTook                time.Duration
	helpers                  int
	pid                      int
	front                    *behind
	suite                    *Suite

	t        testing.TB
	config   Config
	evidence string
	open     bool
	// noPicture: a wait that times out leaves no picture of the page.
	noPicture bool
	log       string
	// logFrom is where this session's part of the log starts: a Suite's sessions share one log.
	logFrom   int64
	eventFrom int64
	// run counts the runs of the app: a Proof is good only for the one it was made in.
	run int
}

// One right-ctl order may take a minute at most, so a longer wait is several.
const longestOrder = 50 * time.Second

func qa(config Config, verb string, extra []string, steps any) (json.RawMessage, error) {
	if config.control != nil && verb != "close" && config.control.stopped.Load() {
		return nil, errors.New("journey controller disconnected")
	}
	return config.rightCtl(append([]string{"qa", verb, "--app", config.App}, extra...), steps)
}

type replyBuffer struct {
	data     bytes.Buffer
	overflow bool
}

func (b *replyBuffer) Write(p []byte) (int, error) {
	n := min(len(p), (8<<20)-b.data.Len())
	b.overflow = b.overflow || n != len(p)
	b.data.Write(p[:n])
	return len(p), nil
}
func (b *replyBuffer) Bytes() []byte  { return b.data.Bytes() }
func (b *replyBuffer) String() string { return b.data.String() }

func (c Config) controller(ctx context.Context, args []string) (*exec.Cmd, error) {
	if slices.Contains(args, "--suite-root") {
		return nil, errors.New("a controller order cannot override the suite folder")
	}
	if err := c.checkSuiteRoot(); err != nil {
		return nil, err
	}
	if c.SuiteRoot != "" {
		args = append([]string{"--suite-root", c.SuiteRoot}, args...)
	}
	return exec.CommandContext(ctx, c.RightCtl, args...), nil
}

// Classify the original verb and its deadline before adding global CLI options.
func (c Config) rightCtl(args []string, steps any) (json.RawMessage, error) {
	what := "right-ctl " + strings.Join(args[:min(2, len(args))], " ")
	limit := 90 * time.Second
	if len(args) > 1 {
		switch args[1] {
		case "open", "restart":
			limit = 3 * time.Minute
		case "close":
			limit = 5 * time.Minute
		}
	}
	ctx, cancel := context.WithTimeout(context.Background(), limit)
	defer cancel()
	cmd, err := c.controller(ctx, args)
	if err != nil {
		return nil, err
	}
	cmd.WaitDelay = 5 * time.Second
	cmd.SysProcAttr = proc.PlainSysProcAttr()
	var stdout, stderr replyBuffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	if steps != nil {
		input, err := json.Marshal(steps)
		if err != nil {
			return nil, fmt.Errorf("%s: %w", what, err)
		}
		cmd.Stdin = bytes.NewReader(input)
	}
	err = cmd.Run()
	if ctx.Err() != nil {
		return nil, fmt.Errorf("%s: deadline expired", what)
	}
	if stdout.overflow || stderr.overflow {
		return nil, fmt.Errorf("%s: reply exceeds size limit", what)
	}
	if err != nil {
		var exit *exec.ExitError
		if errors.As(err, &exit) {
			if steps != nil {
				if refusedStep(stdout.Bytes()) {
					return stdout.Bytes(), nil
				}
				var said struct {
					Error json.RawMessage `json:"error"`
				}
				_ = json.Unmarshal(stderr.Bytes(), &said)
				return nil, fmt.Errorf("%s: %s", what, code(said.Error))
			}
			return nil, fmt.Errorf("%s: %s", what, strings.TrimSpace(stderr.String()))
		}
		return nil, fmt.Errorf("%s: %w", what, err)
	}
	if !json.Valid(stdout.Bytes()) {
		return nil, fmt.Errorf("%s: its answer is not JSON", what)
	}
	return stdout.Bytes(), nil
}

// refusedStep says whether right-ctl printed a reply for each step it ran and one of them was refused. It exits with a failure
// then, and the replies say which step and why. A failure beside good replies only is right-ctl's own.
func refusedStep(printed []byte) bool {
	var replies []struct {
		OK *bool `json:"ok"`
	}
	if json.Unmarshal(printed, &replies) != nil {
		return false
	}
	refused := false
	for _, reply := range replies {
		if reply.OK == nil {
			return false
		}
		refused = refused || !*reply.OK
	}
	return refused
}

// begin is a session for journey that is not open yet: its evidence folder is EvidenceRoot/journey.
func begin(t testing.TB, config Config, journey string) *Session {
	t.Helper()
	if err := config.admit(); err != nil {
		t.Fatal(err)
	}
	s := &Session{t: t, config: config, evidence: filepath.Join(config.EvidenceRoot, journey)}
	if !filepath.IsLocal(journey) {
		t.Fatalf("%q does not name a folder in the evidence root", journey)
	}
	if info, err := ownerpath.Look(s.evidence); err != nil || info != nil && !info.IsDir() {
		t.Fatal("the journey's evidence folder is not a plain folder in the evidence root")
	}
	if err := os.MkdirAll(s.evidence, 0o755); err != nil {
		t.Fatalf("evidence folder: %v", err)
	}
	if config.EventLog != "" {
		from, err := eventlog.Len(config.EventLog)
		if err != nil {
			t.Fatalf("the app's event log: %v", err)
		}
		s.eventFrom = from
	}
	return s
}

// launch sends `qa open`. After an error s.open says whether there can be something to close.
func (s *Session) launch() error {
	// Again at each launch: a folder can have been replaced since the last one.
	err := s.config.admit()
	if err != nil {
		return err
	}
	if s.bound, err = s.config.Isolation.bind(); err != nil {
		return err
	}
	if c := s.config.control; c != nil {
		c.mu.Lock()
		defer c.mu.Unlock()
		if c.stopped.Load() {
			return errors.New("controller disconnected before open")
		}
	}
	// right-ctl starts this file and no other, now and at every restart.
	sum, err := observation.Digest(s.config.AppExe)
	if err != nil {
		return errors.New("cannot identify the private app")
	}
	if s.suite != nil && s.suite.observation != nil && sum != s.suite.observation.AppSHA256 {
		return errors.New("the private app is not the file this run was given")
	}
	args := []string{"--exe", s.config.AppExe, "--sha256", sum}
	if s.config.Visible {
		args = append(args, "--visible")
	} else {
		watch, err := stayBehind(s.config.AppExe)
		if err != nil {
			return err
		}
		s.front = watch
	}
	opened, err := qa(s.config, "open", args, nil)
	// Refused because of a session that someone else has open: that one is not ours to close.
	if err != nil && someoneElses(err.Error()) {
		_ = s.front.end()
		return err
	}
	// An open that failed later can have started the app and copied the data: it is closed too.
	s.open = true
	if c := s.config.control; c != nil {
		c.owned = true
	}
	if err != nil {
		return err
	}
	var report struct {
		Log    string `json:"log"`
		PID    int    `json:"pid"`
		Open   bool   `json:"open"`
		Hidden bool   `json:"hidden"`
	}
	if err := json.Unmarshal(opened, &report); err != nil {
		return fmt.Errorf("read the report of qa open: %w", err)
	}
	if s.config.control != nil && (!report.Open || report.Hidden == s.config.Visible || report.PID <= 0) {
		return errors.New("expected a private session, hidden unless its journey is native, with a process identity")
	}
	s.pid = report.PID
	s.log = report.Log
	return s.front.fault()
}

// Open opens a session for journey: its evidence folder is EvidenceRoot/journey.
func Open(t testing.TB, config Config, journey string) *Session {
	t.Helper()
	s := begin(t, config, journey)
	t.Cleanup(func() {
		if s.open {
			s.Close()
		}
	})
	if err := s.launch(); err != nil {
		t.Fatal(err)
	}
	s.closeBeforeDeadline()
	return s
}

// Log is what the app has written to its output and its error output since the session opened (in a Suite, since the
// journey began),
// restarts included. A log that cannot be read ends the test. It can name the owner's files: keep it
// out of messages.
func (s *Session) Log() string {
	s.t.Helper()
	if s.log == "" {
		s.t.Fatal("right-ctl named no app log for this session")
	}
	log, err := os.ReadFile(s.log)
	if err != nil {
		s.t.Fatal(err)
	}
	return string(log[min(s.logFrom, int64(len(log))):])
}

// Restart quits the app and starts it again on the data the session has now.
func (s *Session) Restart() {
	s.t.Helper()
	// Revoked first: a restart that fails part way must not leave an old Proof good.
	s.Revoke()
	if err := s.restart(); err != nil {
		s.t.Fatal(err)
	}
}

// SecondStart starts the app once more while it runs and returns how that start ended: a single-instance app hands over
// and exits with 0. The dev entry takes --qa-session-second for it. The running app and its data stay as they are.
func (s *Session) SecondStart() int {
	s.t.Helper()
	answer, err := qa(s.config, "second", nil, nil)
	if err != nil {
		s.t.Fatal(err)
	}
	code, err := secondCode(answer)
	if err != nil {
		s.t.Fatal(err)
	}
	return code
}

// secondCode reads the answer to a second start. The first app must still run, and a start that a signal ended has no code.
func secondCode(answer []byte) (int, error) {
	var report struct {
		Second struct {
			Code *int `json:"code"`
		} `json:"second"`
		Running bool `json:"running"`
	}
	if err := json.Unmarshal(answer, &report); err != nil {
		return 0, fmt.Errorf("the second start: %w", err)
	}
	if !report.Running {
		return 0, errors.New("the running app ended with the second start")
	}
	if report.Second.Code == nil {
		return 0, errors.New("the second start ended without an exit code")
	}
	return *report.Second.Code, nil
}

// restart starts the app again and notes its new process.
func (s *Session) restart() error {
	began := time.Now()
	answer, err := qa(s.config, "restart", nil, nil)
	var a *observation.Session
	if s.suite != nil && s.suite.observation != nil {
		a = s.suite.observation
		a.Phases.RestartMS += time.Since(began).Milliseconds()
	}
	if err != nil {
		return err
	}
	var report struct {
		PID int `json:"pid"`
	}
	if json.Unmarshal(answer, &report) != nil || report.PID <= 0 {
		if a == nil {
			return nil
		}
		return errors.New("the restarted app has no process identity")
	}
	s.pid = report.PID
	if a != nil {
		a.Restarts = append(a.Restarts, report.PID)
	}
	return s.front.fault()
}

// leftOver is how right-ctl refuses a close whose restore is verified while the app's helpers still run.
var leftOver = regexp.MustCompile(`the restore is verified, but .* still running: ([^;"]+)`)

// Close closes the app, puts the owner's data back and returns right-ctl's report, whose restore says
// "verified": true. Anything else fails the test, which goes on. The test's end calls it if the
// journey did not.
func (s *Session) Close() json.RawMessage {
	s.t.Helper()
	report, err := s.finish()
	if err != nil {
		s.t.Errorf("%v", err)
		return report
	}
	s.t.Logf("closed: restore %s", s.restoreState)
	return report
}

func (s *Session) finish() (json.RawMessage, error) {
	report, err := s.closeApp()
	return report, errors.Join(err, s.front.end())
}

func (s *Session) closeApp() (json.RawMessage, error) {
	s.open = false
	s.run++
	if c := s.config.control; c != nil {
		c.mu.Lock()
		defer c.mu.Unlock()
		if !c.owned {
			return nil, errors.New("no owned session to close")
		}
		c.owned = false
	}
	s.closeState, s.restoreState = observation.Unsuccessful, observation.Unsuccessful
	began := time.Now()
	report, err := qa(s.config, "close", nil, nil)
	s.closeTook = time.Since(began)
	if err != nil {
		if left := leftOver.FindStringSubmatch(err.Error()); left != nil {
			if s.config.Isolation == nil {
				s.restoreState = observation.Verified
			}
			return nil, fmt.Errorf("restored, but still running: %s; end them, then close the session again", left[1])
		}
		return nil, fmt.Errorf("NOT RESTORED: %w", err)
	}
	return report, s.verifyClose(report)
}

// someoneElses says whether what right-ctl said of an open is that another session is open: not ours to close.
func someoneElses(said string) bool {
	return strings.Contains(said, "is already recorded") || strings.Contains(said, "another qa open")
}

// Command runs a product command of the app under test, `right-ctl <app> <args>`, such as
// Command("open", path), and returns what it printed.
func (s *Session) Command(args ...string) (json.RawMessage, error) {
	if err := s.config.refuseNever(args); err != nil {
		return nil, err
	}
	return s.config.rightCtl(append([]string{s.config.App}, args...), nil)
}

// harmless are the parameters whose values an error may show.
var harmless = []string{"selector", "state", "frame", "timeoutMs", "window"}

// withheld stands in an error for a value it may not show.
const withheld = "(not shown)"

// named is selector as this session's errors may show it.
func (s *Session) named(selector string) string {
	if s.config.PrivateSelectors {
		return withheld
	}
	return selector
}

// describe is params for this session's errors.
func (s *Session) describe(params map[string]any) string {
	if s.config.PrivateSelectors && params["selector"] != nil {
		params = maps.Clone(params)
		params["selector"] = withheld
	}
	return describe(params)
}

// describe is params for an error: every name, and the values of the harmless ones only.
func describe(params any) string {
	plain, err := json.Marshal(params)
	if err != nil {
		return "(unreadable parameters)"
	}
	var value any
	decoder := json.NewDecoder(bytes.NewReader(plain))
	decoder.UseNumber()
	if err := decoder.Decode(&value); err != nil {
		return "(unreadable parameters)"
	}
	return shown(value, false)
}

func shown(value any, open bool) string {
	switch value := value.(type) {
	case map[string]any:
		parts := make([]string, 0, len(value))
		for _, name := range slices.Sorted(maps.Keys(value)) {
			parts = append(parts, name+": "+shown(value[name], slices.Contains(harmless, name)))
		}
		return "{" + strings.Join(parts, ", ") + "}"
	case []any:
		parts := make([]string, 0, len(value))
		for _, one := range value {
			parts = append(parts, shown(one, open))
		}
		return "[" + strings.Join(parts, ", ") + "]"
	default:
		if open {
			return fmt.Sprint(value)
		}
		return "(not shown)"
	}
}

var plainCode = regexp.MustCompile(`^[A-Za-z][A-Za-z0-9_.-]{0,63}$`)

// code is what an error may say of right-ctl's own error: its code. Its message can quote the page or the
// order.
func code(refusal json.RawMessage) string {
	var said struct {
		Code string `json:"code"`
	}
	if err := json.Unmarshal(refusal, &said); err != nil || !plainCode.MatchString(said.Code) {
		return "refused, with no code (its message is not shown)"
	}
	return "refused: " + said.Code + " (its message is not shown)"
}

type step struct {
	Method string         `json:"method"`
	Params map[string]any `json:"params"`
}

// addressed is steps with the configured window named in each order that names none. The caller's params are not changed.
func (c Config) addressed(steps []step) []step {
	if c.Window == "" {
		return steps
	}
	out := make([]step, 0, len(steps))
	for _, one := range steps {
		if _, named := one.Params["window"]; !named {
			params := map[string]any{"window": c.Window}
			maps.Copy(params, one.Params)
			one.Params = params
		}
		out = append(out, one)
	}
	return out
}

// Do sends one order of the dev entry (key, drag, wheel, set_viewport, dom with styles, errors and so
// on) and returns its result. A refusal is an error, not a failed test; it names no typed text.
func (s *Session) Do(method string, params map[string]any) (json.RawMessage, error) {
	if params == nil {
		params = map[string]any{}
	}
	if err := s.config.refuseNever([]step{{method, params}}); err != nil {
		return nil, err
	}
	answer, err := qa(s.config, "do", nil, s.config.addressed([]step{{method, params}}))
	if err != nil {
		return nil, fmt.Errorf("%s %s: %w", method, s.describe(params), err)
	}
	var replies []struct {
		OK     bool            `json:"ok"`
		Result json.RawMessage `json:"result"`
		Error  json.RawMessage `json:"error"`
	}
	if err := json.Unmarshal(answer, &replies); err != nil {
		return nil, fmt.Errorf("%s %s: its answer is not a list of replies", method, s.describe(params))
	}
	if len(replies) != 1 {
		return nil, fmt.Errorf("%s %s: %d replies to one order", method, s.describe(params), len(replies))
	}
	if !replies[0].OK {
		return nil, fmt.Errorf("%s %s: %s", method, s.describe(params), code(replies[0].Error))
	}
	return replies[0].Result, nil
}

// order sends one order and reads its result into result, which may be nil.
func (s *Session) order(method string, params map[string]any, result any) {
	s.t.Helper()
	answer, err := s.Do(method, params)
	if err != nil {
		s.t.Fatal(err)
	}
	if result == nil {
		return
	}
	if err := json.Unmarshal(answer, result); err != nil {
		s.t.Fatalf("%s %s: its result has another form", method, s.describe(params))
	}
}

// Wait waits until selector is state ("visible", "absent", "enabled" and so on).
func (s *Session) Wait(selector, state string, limit time.Duration) {
	s.t.Helper()
	s.WaitFor(map[string]any{"selector": selector, "state": state}, limit)
}

// WaitValue waits until the field selector holds exactly text.
func (s *Session) WaitValue(selector, text string, limit time.Duration) {
	s.t.Helper()
	s.WaitFor(map[string]any{"selector": selector, "state": "value", "equals": text}, limit)
}

// WaitFor waits until a `wait` condition holds, for the ones Wait has no words for, such as one with a
// frame.
func (s *Session) WaitFor(condition map[string]any, limit time.Duration) {
	s.t.Helper()
	params := maps.Clone(condition)
	params["timeoutMs"] = min(limit, longestOrder).Milliseconds()
	for range limit/longestOrder + 1 {
		var reply struct {
			Matched bool `json:"matched"`
		}
		s.order("wait", params, &reply)
		if reply.Matched {
			return
		}
	}
	if !s.noPicture {
		s.Screenshot("timed-out")
	}
	s.t.Fatalf("not true within %v: %s", limit, s.describe(condition))
}

// PictureOnTimeout turns the picture of a wait that times out off or on again; it is on at first. Turn it
// off while the page shows secrets.
func (s *Session) PictureOnTimeout(on bool) {
	s.noPicture = !on
}

// Click waits until selector is visible and clicks it.
func (s *Session) Click(selector string) {
	s.t.Helper()
	s.Wait(selector, "visible", 30*time.Second)
	s.order("click", map[string]any{"selector": selector}, nil)
}

// ClickText clicks the one element that shows exactly text.
func (s *Session) ClickText(text string) {
	s.t.Helper()
	s.order("click", map[string]any{"text": text}, nil)
}

// TypeInto types text into the field and waits until it is all there: the order returns once the keys
// are posted, before the page has them.
func (s *Session) TypeInto(selector, text string) {
	s.t.Helper()
	s.Click(selector)
	s.order("type", map[string]any{"text": text}, nil)
	s.WaitValue(selector, text, 20*time.Second)
}

// Texts is the text of every element selector names, as the page shows it.
func (s *Session) Texts(selector string) []string {
	s.t.Helper()
	var reply struct {
		Matches *[]struct {
			Text string `json:"text"`
		} `json:"matches"`
	}
	s.order("dom", map[string]any{"selector": selector, "all": true}, &reply)
	if reply.Matches == nil {
		s.t.Fatalf("dom %s: the answer names no matches", s.named(selector))
	}
	texts := make([]string, 0, len(*reply.Matches))
	for _, m := range *reply.Matches {
		texts = append(texts, m.Text)
	}
	return texts
}

// Screenshot saves what the window shows, for the person who judges the run.
func (s *Session) Screenshot(name string) {
	s.t.Helper()
	var reply struct {
		Path string `json:"path"`
	}
	s.order("screenshot", map[string]any{}, &reply)
	if err := copyFile(filepath.Join(s.evidence, name+".png"), reply.Path); err != nil {
		s.t.Fatalf("screenshot %s: %v", name, err)
	}
}

// copyFile writes beside the target and renames, so a stopped run leaves no half picture.
func copyFile(to, from string) (err error) {
	source, err := os.Open(from)
	if err != nil {
		return err
	}
	defer source.Close()
	part, err := os.CreateTemp(filepath.Dir(to), filepath.Base(to)+".part-*")
	if err != nil {
		return err
	}
	defer func() {
		if err != nil {
			err = errors.Join(err, os.Remove(part.Name()))
		}
	}()
	_, err = io.Copy(part, source)
	if err = errors.Join(err, part.Close()); err != nil {
		return err
	}
	return os.Rename(part.Name(), to)
}
