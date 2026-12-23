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
// A test binary that is killed, by its own -test.timeout too, closes nothing: run it without a timeout.
package rightctl

import (
	"bytes"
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

	"github.com/bogusyogi/rightkit/qa/go/proc"
)

// Config is what a session needs from its caller. Every path must be absolute and must exist.
type Config struct {
	// App is the app's id for `right-ctl qa --app`.
	App string
	// RightCtl is the right-ctl executable.
	RightCtl string
	// AppExe is the app executable that `right-ctl qa open --exe` launches.
	AppExe string
	// EvidenceRoot receives one sub-folder per journey, holding its screenshots.
	EvidenceRoot string
	// Visible shows the app's window. Without it the app runs hidden.
	Visible bool
	// Fresh is a first run: the app starts on a new, empty folder under the journey's evidence folder
	// and a new credential scope, and the owner's data is not touched. An app whose dev program cannot
	// redirect everything is refused. Close deletes the folder. A first run cannot restart.
	Fresh bool

	firstRun string
}

// Session is one tester session. A failed step ends the test.
type Session struct {
	t        testing.TB
	config   Config
	evidence string
	open     bool
	// noPicture: a wait that times out leaves no picture of the page.
	noPicture bool
	log       string
}

// One right-ctl order may take a minute at most, so a longer wait is several.
const longestOrder = 50 * time.Second

func qa(config Config, verb string, extra []string, steps any) (json.RawMessage, error) {
	args := append([]string{"qa", verb, "--app", config.App}, extra...)
	return rightCtl(config.RightCtl, args, steps, config.firstRun)
}

func rightCtl(program string, args []string, steps any, firstRun string) (json.RawMessage, error) {
	what := "right-ctl " + strings.Join(args[:min(2, len(args))], " ")
	cmd := exec.Command(program, args...)
	cmd.SysProcAttr = proc.PlainSysProcAttr()
	cmd.Env = firstRunEnviron(os.Environ(), firstRun)
	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	if steps != nil {
		input, err := json.Marshal(steps)
		if err != nil {
			return nil, fmt.Errorf("%s: %w", what, err)
		}
		cmd.Stdin = bytes.NewReader(input)
	}
	if err := cmd.Run(); err != nil {
		var exit *exec.ExitError
		if errors.As(err, &exit) {
			if steps != nil {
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

// Open opens a session for journey: its evidence folder is EvidenceRoot/journey.
func Open(t testing.TB, config Config, journey string) *Session {
	t.Helper()
	for _, path := range []string{config.RightCtl, config.AppExe, config.EvidenceRoot} {
		if !filepath.IsAbs(path) {
			t.Fatalf("not an absolute path: %q", path)
		}
		if _, err := os.Stat(path); err != nil {
			t.Fatal(err)
		}
	}
	s := &Session{t: t, config: config, evidence: filepath.Join(config.EvidenceRoot, journey)}
	if err := os.MkdirAll(s.evidence, 0o755); err != nil {
		t.Fatalf("evidence folder: %v", err)
	}
	if config.Fresh {
		folder, err := firstRunFolder(config.AppExe, s.evidence)
		if err != nil {
			t.Fatal(err)
		}
		s.config.firstRun, config.firstRun = folder, folder
	}
	args := []string{"--exe", config.AppExe}
	if config.Visible {
		args = append(args, "--visible")
	}
	opened, err := qa(config, "open", args, nil)
	// Refused because of a session that someone else has open: that one is not ours to close.
	if err != nil && (strings.Contains(err.Error(), "is already recorded") || strings.Contains(err.Error(), "another qa open")) {
		t.Fatal(err)
	}
	// An open that failed later can have started the app and copied the data: it is closed too.
	s.open = true
	t.Cleanup(func() {
		if s.open {
			s.Close()
		}
	})
	if err != nil {
		t.Fatal(err)
	}
	var report struct {
		Log string `json:"log"`
	}
	if err := json.Unmarshal(opened, &report); err != nil {
		t.Fatalf("read the report of qa open: %v", err)
	}
	s.log = report.Log
	if config.Fresh && !strings.Contains(s.Log(), firstRunMarker) {
		t.Fatal("the dev app did not report a first run")
	}
	return s
}

// Log is what the app has written to its output and its error output since the session opened,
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
	return string(log)
}

// Restart quits the app and starts it again on the data the session has now.
func (s *Session) Restart() {
	s.t.Helper()
	if _, err := qa(s.config, "restart", nil, nil); err != nil {
		s.t.Fatal(err)
	}
}

// leftOver is how right-ctl refuses a close whose restore is verified while the app's helpers still run.
var leftOver = regexp.MustCompile(`the restore is verified, but .* still running: ([^;"]+)`)

// Close closes the app, puts the owner's data back and returns right-ctl's report, whose restore says
// "verified": true. Anything else fails the test, which goes on. The test's end calls it if the
// journey did not.
func (s *Session) Close() json.RawMessage {
	s.t.Helper()
	s.open = false
	report, err := qa(s.config, "close", nil, nil)
	if err != nil {
		if left := leftOver.FindStringSubmatch(err.Error()); left != nil {
			s.t.Errorf("restored, but still running: %s; end them, then close the session again", left[1])
			return nil
		}
		s.t.Errorf("NOT RESTORED: %v", err)
		return nil
	}
	var said struct {
		Restore struct {
			Verified bool `json:"verified"`
		} `json:"restore"`
	}
	if err := json.Unmarshal(report, &said); err != nil || !said.Restore.Verified {
		s.t.Errorf("NOT RESTORED: %s", report)
		return report
	}
	s.t.Logf("closed: %s", bytes.TrimSpace(report))
	return report
}

// Command runs a product command of the app under test, `right-ctl <app> <args>`, such as
// Command("open", path), and returns what it printed.
func (s *Session) Command(args ...string) (json.RawMessage, error) {
	return rightCtl(s.config.RightCtl, append([]string{s.config.App}, args...), nil, s.config.firstRun)
}

// harmless are the parameters whose values an error may show.
var harmless = []string{"selector", "state", "frame", "timeoutMs", "window"}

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

// Do sends one order of the dev entry (key, drag, wheel, set_viewport, dom with styles, errors and so
// on) and returns its result. A refusal is an error, not a failed test; it names no typed text.
func (s *Session) Do(method string, params map[string]any) (json.RawMessage, error) {
	if params == nil {
		params = map[string]any{}
	}
	answer, err := qa(s.config, "do", nil, []step{{method, params}})
	if err != nil {
		return nil, fmt.Errorf("%s %s: %w", method, describe(params), err)
	}
	var replies []struct {
		OK     bool            `json:"ok"`
		Result json.RawMessage `json:"result"`
		Error  json.RawMessage `json:"error"`
	}
	if err := json.Unmarshal(answer, &replies); err != nil {
		return nil, fmt.Errorf("%s %s: its answer is not a list of replies", method, describe(params))
	}
	if len(replies) != 1 {
		return nil, fmt.Errorf("%s %s: %d replies to one order", method, describe(params), len(replies))
	}
	if !replies[0].OK {
		return nil, fmt.Errorf("%s %s: %s", method, describe(params), code(replies[0].Error))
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
		s.t.Fatalf("%s %s: its result has another form", method, describe(params))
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
	s.t.Fatalf("not true within %v: %s", limit, describe(condition))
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
		s.t.Fatalf("dom %s: the answer names no matches", selector)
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
