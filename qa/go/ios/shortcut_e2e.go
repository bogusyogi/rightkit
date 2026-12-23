package ios

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"time"
)

// TraceVocabulary names the events of the app's device trace.
type TraceVocabulary struct {
	Started, Ready, Failed, Cancelled string
	Finished                          []string
	// EmptyError is the error of a Failed event that still counts as a completed decode.
	EmptyError string
	// CaptureEvent summarises one session's capture; Require fields must equal their values, Positive
	// fields must be above zero and Zero fields absent or zero.
	CaptureEvent   string
	Require        *Object
	Positive, Zero []string
}

// ShortcutE2EConfig holds the app's values for a real-Shortcut run.
type ShortcutE2EConfig struct {
	BundleID, AppGroup, ProcessName, ShortcutName, CancelURL string
	// TraceFile is the trace's path inside the app group container.
	TraceFile string
	Trace     TraceVocabulary
}

// ShortcutE2EOptions is one run. Device and Output are required; Output must not exist.
type ShortcutE2EOptions struct {
	Device, Output string
	Cold           bool
	Entry          string // "shortcut-url" (default) or "action-button"
	NativeDriver   string
	Duration       float64 // seconds; 4 when 0
}

// ParseShortcutE2EConfig reads the shortcutE2e section.
func ParseShortcutE2EConfig(section any) (ShortcutE2EConfig, error) {
	f := &fields{}
	root := f.object(section, "shortcutE2e")
	value := func(name string) string { return f.text(root.Get(name), "shortcutE2e."+name) }
	config := ShortcutE2EConfig{
		BundleID: value("bundleId"), AppGroup: value("appGroup"), ProcessName: value("processName"),
		ShortcutName: value("shortcutName"), CancelURL: value("cancelUrl"), TraceFile: value("traceFile"),
	}
	trace := f.object(root.Get("trace"), "shortcutE2e.trace")
	event := func(name string) string { return f.text(trace.Get(name), "shortcutE2e.trace."+name) }
	capture := f.object(trace.Get("capture"), "shortcutE2e.trace.capture")
	config.Trace = TraceVocabulary{
		Started: event("started"), Ready: event("ready"), Failed: event("failed"), Cancelled: event("cancelled"),
		EmptyError:   event("emptyError"),
		Finished:     f.texts(trace.Get("finished"), "shortcutE2e.trace.finished"),
		CaptureEvent: f.text(capture.Get("event"), "shortcutE2e.trace.capture.event"),
		Require:      f.object(capture.Get("require"), "shortcutE2e.trace.capture.require"),
		Positive:     f.texts(capture.Get("positive"), "shortcutE2e.trace.capture.positive"),
		Zero:         f.texts(capture.Get("zero"), "shortcutE2e.trace.capture.zero"),
	}
	return config, f.err
}

// parseTraceRows reads a copied trace; unreadable lines are counted. A null row is an error.
func parseTraceRows(data string) (rows []*Object, malformed int, err error) {
	lines := splitLines(data)
	if len(lines) > 0 && lines[len(lines)-1] == "" {
		lines = lines[:len(lines)-1]
	}
	for _, line := range lines {
		value, parseErr := ParseJSON([]byte(line))
		if parseErr != nil {
			malformed++
			continue
		}
		if value == nil {
			return nil, malformed, errors.New("Cannot read properties of null (reading 'event')")
		}
		row, ok := value.(*Object)
		if !ok {
			row = NewObject()
		}
		rows = append(rows, row)
	}
	return rows, malformed, nil
}

func sameSessionID(a, b *Object) bool {
	x, xok := a.Lookup("session_id")
	y, yok := b.Lookup("session_id")
	return jsSame(x, xok, y, yok)
}

func sessionFinished(rows []*Object, session *Object, finished []string) bool {
	return slices.ContainsFunc(rows, func(row *Object) bool {
		return sameSessionID(row, session) && isOneOf(row, "event", finished)
	})
}

// decimalText is a non-negative decimal number as JavaScript's Number() reads it. ParseFloat alone also
// reads "inf", "infinity", "nan" and hexadecimal floats, which Number() refuses.
var decimalText = regexp.MustCompile(`^\+?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?$`)

// above0 is JavaScript's `value > 0`, except that a hexadecimal, octal or binary string is refused.
func above0(value any) bool {
	switch v := value.(type) {
	case float64:
		return v > 0
	case bool:
		return v
	case string:
		s := jsTrim(v)
		if s == "Infinity" || s == "+Infinity" {
			return true
		}
		if !decimalText.MatchString(s) {
			return false
		}
		n, err := strconv.ParseFloat(s, 64)
		return err == nil && n > 0
	}
	return false
}

// judgeSession says why a session does not prove a completed recording, or returns the two events that do.
// session is any row of that session.
func judgeSession(rows []*Object, session *Object, trace TraceVocabulary) (summary, terminal *Object, err error) {
	for _, row := range slices.Backward(rows) {
		if !sameSessionID(row, session) {
			continue
		}
		if summary == nil && isText(row, "event", trace.CaptureEvent) {
			summary = row
		}
		if terminal == nil && isOneOf(row, "event", []string{trace.Ready, trace.Failed, trace.Cancelled}) {
			terminal = row
		}
	}
	healthy := summary != nil
	for _, field := range trace.Require.Keys() {
		got, present := summary.Lookup(field)
		healthy = healthy && jsSame(got, present, trace.Require.Get(field), true)
	}
	for _, field := range trace.Positive {
		healthy = healthy && above0(summary.Get(field))
	}
	if !healthy {
		return nil, nil, errors.New("Missing healthy production capture summary")
	}
	for _, field := range trace.Zero {
		if truthy(summary.Get(field)) {
			return nil, nil, errors.New("Capture conversion errors/drops")
		}
	}
	if terminal == nil || isText(terminal, "event", trace.Cancelled) {
		return nil, nil, errors.New("Missing completed decode outcome")
	}
	if isText(terminal, "event", trace.Failed) && !isText(terminal, "error", trace.EmptyError) {
		return nil, nil, fmt.Errorf("Decode failed: %s", text(terminal, "error"))
	}
	return summary, terminal, nil
}

type processResult struct {
	stdout, stderr string
	ok             bool
}

// spawn runs a command with a time limit. A command that did not start or did not end is an error.
func spawn(timeout time.Duration, name string, args ...string) (processResult, error) {
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	var stdout, stderr bytes.Buffer
	command := exec.CommandContext(ctx, name, args...)
	command.Stdout, command.Stderr = &stdout, &stderr
	command.WaitDelay = 2 * time.Second
	err := command.Run()
	result := processResult{stdout: stdout.String(), stderr: stderr.String(), ok: err == nil}
	var exit *exec.ExitError
	switch {
	case ctx.Err() != nil || errors.Is(err, exec.ErrWaitDelay):
		return result, fmt.Errorf("spawnSync %s ETIMEDOUT", name)
	case errors.Is(err, exec.ErrNotFound) || errors.Is(err, fs.ErrNotExist):
		return result, fmt.Errorf("spawnSync %s ENOENT", name)
	case err != nil && !errors.As(err, &exit):
		return result, fmt.Errorf("spawnSync %s: %w", name, err)
	}
	return result, nil
}

func encodeURIComponent(s string) string {
	var out strings.Builder
	for _, b := range []byte(s) {
		if b >= 'a' && b <= 'z' || b >= 'A' && b <= 'Z' || b >= '0' && b <= '9' || strings.IndexByte("-_.!~*'()", b) >= 0 {
			out.WriteByte(b)
		} else {
			fmt.Fprintf(&out, "%%%02X", b)
		}
	}
	return out.String()
}

// appProcesses returns the process ids of the app's main executable in the JSON of `devicectl device
// info processes`. A list or an entry that cannot be read is an error, not "none".
func appProcesses(data []byte, name, processName string) ([]any, error) {
	parsed, err := ParseJSON(data)
	if err != nil {
		return nil, err
	}
	root, _ := parsed.(*Object)
	result, _ := root.Get("result").(*Object)
	listed, ok := result.Get("runningProcesses").([]any)
	if !ok {
		return nil, fmt.Errorf("%s has no result.runningProcesses list", name)
	}
	pids := []any{}
	for _, item := range listed {
		process, ok := item.(*Object)
		if !ok {
			return nil, fmt.Errorf("%s has an entry that is not a process", name)
		}
		var executable string
		// A missing executable is another process; one that is not a string cannot be judged.
		if value, present := process.Lookup("executable"); present && value != nil {
			if executable, ok = value.(string); !ok {
				return nil, fmt.Errorf("%s has a process whose executable is not a string", name)
			}
		}
		if !strings.HasSuffix(executable, "/"+processName+".app/"+processName) {
			continue
		}
		pid, ok := process.Get("processIdentifier").(float64)
		if !ok {
			return nil, fmt.Errorf("%s has a process without processIdentifier", name)
		}
		pids = append(pids, pid)
	}
	return pids, nil
}

// RunShortcutE2E drives the installed app on the named device through its real Shortcut and microphone.
// It writes receipt.json into Output and prints the receipt to stdout, also when the run fails. The
// returned status is true only for PASS; err is the failure of the run itself.
func RunShortcutE2E(config ShortcutE2EConfig, options ShortcutE2EOptions, stdout io.Writer) (passed bool, err error) {
	device, output, entry, duration := options.Device, filepath.Clean(options.Output), options.Entry, options.Duration
	if device == "" || options.Output == "" {
		return false, errors.New("--device and --output are required")
	}
	if entry == "" {
		entry = "shortcut-url"
	}
	if duration == 0 {
		duration = 4
	}
	trace := config.Trace
	if err := os.MkdirAll(filepath.Dir(output), 0o777); err != nil {
		return false, err
	}
	if err := os.Mkdir(output, 0o777); err != nil {
		return false, err
	}
	receipt := NewObject().Set("status", "FAIL").Set("device", device).Set("cold", options.Cold).Set("entry", entry).
		Set("boundary", "Real installed Shortcut & microphone; ambient audio, no supplied speech/media/accuracy guarantee")
	at := func(name string) string { return filepath.Join(output, name) }

	run := func(args ...string) error {
		full := append(append([]string{"devicectl", "device"}, args...), "--device", device, "--timeout", "8")
		result, err := spawn(12*time.Second, "xcrun", full...)
		if err != nil {
			return err
		}
		if !result.ok {
			message := jsTrim(result.stderr)
			if message == "" {
				message = jsTrim(result.stdout)
			}
			return errors.New(message)
		}
		return nil
	}

	dispatch := func(name string) error {
		if entry == "shortcut-url" {
			return run("process", "openURL", "shortcuts://run-shortcut?name="+encodeURIComponent(config.ShortcutName), "--json-output", at(name+".json"))
		}
		command := NewObject().Set("id", filepath.Base(output)+"-"+name).Set("action", "action").
			Set("app", "com.apple.shortcuts").Set("device", device).Set("delay", 0.5).Set("timeout", 20.0)
		result, err := spawn(30*time.Second, "python3", options.NativeDriver, Stringify(command, "", false))
		if err != nil {
			return err
		}
		if err := os.WriteFile(at(name+"-driver.log"), []byte(result.stdout+result.stderr), 0o666); err != nil {
			return err
		}
		if !result.ok {
			return fmt.Errorf("Native Action Button dispatch failed: %s%s", result.stdout, result.stderr)
		}
		return nil
	}

	malformedLines := NewObject()
	pullEvents := func(name string) ([]*Object, error) {
		target := at(name + "-private.jsonl")
		if err := run("copy", "from", "--domain-type", "appGroupDataContainer", "--domain-identifier", config.AppGroup, "--source", config.TraceFile, "--destination", target); err != nil {
			return nil, err
		}
		data, err := os.ReadFile(target)
		if err != nil {
			return nil, err
		}
		rows, malformed, err := parseTraceRows(string(data))
		if err != nil {
			return nil, err
		}
		receipt.Set("malformedEvidenceLines", malformedLines.Set(name, malformed))
		for _, row := range rows {
			if isText(row, "event", trace.Started) && !truthy(row.Get("session_id")) {
				return nil, errors.New("A start event has no session_id")
			}
		}
		return rows, nil
	}

	// running lists the main app's process ids. A list that cannot be read is an error, not "none".
	running := func(name string) ([]any, error) {
		if err := run("info", "processes", "--search", config.ProcessName, "--json-output", at(name)); err != nil {
			return nil, err
		}
		data, err := os.ReadFile(at(name))
		if err != nil {
			return nil, err
		}
		return appProcesses(data, name, config.ProcessName)
	}

	latestStart := func(rows []*Object) *Object {
		for _, row := range slices.Backward(rows) {
			if isText(row, "event", trace.Started) {
				return row
			}
		}
		return nil
	}

	opened, stopSent := false, false
	steps := func() error {
		baseline, err := pullEvents("baseline")
		if err != nil {
			return err
		}
		if active := latestStart(baseline); active != nil && !sessionFinished(baseline, active, trace.Finished) {
			return errors.New("Recording already active; will not interrupt it")
		}
		if err := run("info", "apps", "--bundle-id", config.BundleID, "--include-all-apps", "--json-output", at("installed-app.json")); err != nil {
			return err
		}
		if options.Cold {
			pids, err := running("processes-before.json")
			if err != nil {
				return err
			}
			for _, pid := range pids {
				if err := run("process", "terminate", "--pid", jsString(pid, true), "--kill"); err != nil {
					return err
				}
			}
			left, err := running("processes-cold.json")
			if err != nil {
				return err
			}
			if len(left) > 0 {
				return errors.New("Main app process still present")
			}
			receipt.Set("terminatedPIDs", pids).Set("mainAppAbsentBeforeDispatch", true)
		}
		receipt.Set("startedUTC", time.Now().UTC().Format("2006-01-02T15:04:05.000Z"))
		// Dispatch may reach the phone even when its acknowledgement times out. The baseline proved no
		// capture was running, so cleanup always cancels after an attempt.
		opened = true
		if err := dispatch("start"); err != nil {
			return err
		}
		time.Sleep(time.Duration(duration * float64(time.Second)))
		rows, err := pullEvents("started")
		if err != nil {
			return err
		}
		starts := []*Object{}
		for _, row := range rows {
			known := slices.ContainsFunc(baseline, func(old *Object) bool {
				return isText(old, "event", trace.Started) && sameSessionID(old, row)
			})
			if isText(row, "event", trace.Started) && !known {
				starts = append(starts, row)
			}
		}
		if len(starts) != 1 {
			return errors.New("Expected exactly one new live recording session")
		}
		session := starts[0]
		receipt.Set("sessionID", session.Get("session_id"))
		// A file copied off the device can lag live state: never toggle again once this session has finished.
		if sessionFinished(rows, session, trace.Finished) {
			return errors.New("Session ended before scheduled Shortcut Stop")
		}
		if err := dispatch("stop"); err != nil {
			return err
		}
		stopSent = true
		time.Sleep(3 * time.Second)
		if rows, err = pullEvents("finished"); err != nil {
			return err
		}
		end := time.Now().Add(20 * time.Second)
		for !sessionFinished(rows, session, trace.Finished) && time.Now().Before(end) {
			time.Sleep(time.Second)
			if rows, err = pullEvents("finished"); err != nil {
				return err
			}
		}
		if !sessionFinished(rows, session, trace.Finished) {
			return errors.New("Correlated Stop completion timeout")
		}
		summary, terminal, err := judgeSession(rows, session, trace)
		if err != nil {
			return err
		}
		receipt.Set("status", "PASS").Set("capture", summary).Set("terminalEvent", terminal.Get("event")).
			Set("terminalError", terminal.Get("error")).Set("stopSent", stopSent)
		return run("capture", "screenshot", "--destination", at("terminal-private.png"))
	}

	failure := steps()
	if failure != nil {
		receipt.Set("status", "FAIL").Set("error", failure.Error())
	}
	if opened {
		// Stop-only cleanup is idempotent and cannot leave a toggle race capturing.
		cleanup := func() error {
			if err := run("process", "openURL", config.CancelURL, "--json-output", at("cleanup.json")); err != nil {
				return err
			}
			time.Sleep(500 * time.Millisecond)
			rows, err := pullEvents("cleanup")
			if err != nil {
				return err
			}
			latest := latestStart(rows)
			receipt.Set("cleanupConfirmed", latest == nil || sessionFinished(rows, latest, trace.Finished))
			return nil
		}
		if err := cleanup(); err != nil {
			receipt.Set("cleanupError", err.Error()).Set("status", "FAIL")
		}
		if !truthy(receipt.Get("cleanupConfirmed")) {
			receipt.Set("status", "FAIL")
		}
	}
	if err := os.WriteFile(at("receipt.json"), []byte(Stringify(receipt, "  ", true)+"\n"), 0o666); err != nil {
		return false, err
	}
	fmt.Fprintln(stdout, Stringify(receipt, "", false))
	return isText(receipt, "status", "PASS"), failure
}
