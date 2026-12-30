package journeys

import (
	"bytes"
	"errors"
	"os/exec"
	"regexp"
	"strconv"
	"strings"
)

// Go's test2json mode marks its control lines with SYN. Match whole events,
// including nested subtests. Plain output and assertions are never events.
var started = regexp.MustCompile(`^=== RUN   (\S+)$`)
var ended = regexp.MustCompile(`^ *--- (PASS|FAIL|SKIP): (\S+) \(([0-9.]+)s\)$`)

// Only these complete messages can be copied into a receipt. Everything else
// may contain paths, credentials, arguments or other test data.
func safeBlockedReason(message string) string {
	const prefix = "blocked: "
	message = strings.TrimSpace(message)
	if len(message) < len(prefix) || !strings.EqualFold(message[:len(prefix)], prefix) {
		return ""
	}
	message = message[len(prefix):]
	for _, allowed := range []string{
		"the previous session has no verified baseline or cleanup",
		"the engine's data root is not the disposable folder; nothing was written",
		"the disposable folder overlaps the owner's real data; nothing was written",
		"the engine's doctor names no data root; nothing was written",
		"the signed-in session does not belong to an enrolled test account",
	} {
		if message == allowed {
			return allowed
		}
	}
	return ""
}

// reconcile reads what each selected test reported. A stream with a repeated, unexpected or impossible event gives no outcomes. One that
// only ends early gives the outcomes of the tests that ended in it, failed for the test that was running, and missing for the rest. Either
// way, and when the program failed after its tests as in its clean-up, there is an error: the program does not pass.
func reconcile(data []byte, selected []string, runErr error) (map[string]TestOutcome, error) {
	return outcomes(data, selected, runErr, "")
}

// outcomes is reconcile for a program the runner stopped because of why, or that was not stopped when why is empty.
func outcomes(data []byte, selected []string, runErr error, why string) (map[string]TestOutcome, error) {
	invalid := errors.New("missing, repeated, unexpected or incomplete Go test event")
	if len(selected) == 0 {
		return nil, invalid
	}
	// The end of a cut stream can hold half a line.
	early := why != "" || !bytes.HasSuffix(data, []byte("\n"))
	data = data[:bytes.LastIndexByte(data, '\n')+1]
	expected := map[string]bool{}
	for _, name := range selected {
		if expected[name] {
			return nil, invalid
		}
		expected[name] = true
	}
	active := map[string]bool{}
	seen := map[string]bool{}
	sections := map[string][]byte{}
	failedRoots := map[string]bool{}
	took := map[string]int64{}
	root, summary := "", ""
	failed := false
	start := 0
	offset := 0
	for offset < len(data) {
		pos := bytes.IndexByte(data[offset:], 0x16)
		if pos < 0 {
			break
		}
		marker := offset + pos
		n := bytes.IndexByte(data[marker:], '\n')
		if n < 0 || summary != "" {
			return nil, invalid
		}
		offset = marker + n + 1
		event := strings.TrimSuffix(string(data[marker+1:offset-1]), "\r")
		switch {
		case event == "PASS" || event == "FAIL":
			if len(active) > 0 || root != "" {
				return nil, invalid
			}
			summary = event
		case strings.HasPrefix(event, "=== NAME  "):
			name := strings.TrimPrefix(event, "=== NAME  ")
			if name != "" && !active[name] {
				return nil, invalid
			}
		case started.MatchString(event):
			name := started.FindStringSubmatch(event)[1]
			if seen[name] {
				return nil, invalid
			}
			if cut := strings.LastIndexByte(name, '/'); cut < 0 {
				if !expected[name] || root != "" {
					return nil, invalid
				}
				root, start = name, marker
			} else if root == "" || !strings.HasPrefix(name, root+"/") {
				return nil, invalid
			}
			seen[name], active[name] = true, true
		case ended.MatchString(event):
			parts := ended.FindStringSubmatch(event)
			name := parts[2]
			if !active[name] {
				return nil, invalid
			}
			delete(active, name)
			if parts[1] == "FAIL" {
				failed = true
				failedRoots[root] = true
			}
			for other := range active {
				if strings.HasPrefix(other, name+"/") {
					return nil, invalid
				}
			}
			if name == root {
				if len(active) != 0 {
					return nil, invalid
				}
				sections[name] = data[start:offset]
				seconds, _ := strconv.ParseFloat(parts[3], 64)
				took[name] = int64(seconds * 1000)
				root = ""
			}
		default:
			// A paused parallel test could write into another case's session.
			return nil, invalid
		}
	}
	if summary != "" && (len(sections) != len(expected) || (summary == "FAIL") != failed) {
		return nil, invalid
	}
	early = early || summary == ""
	var exit *exec.ExitError
	var outside error
	if (failed && (!errors.As(runErr, &exit) || exit.ExitCode() != 1)) || (!failed && runErr != nil) || bytes.Contains(data, []byte("panic: ")) {
		outside = errors.New("program failed outside its named assertions or during cleanup")
	}
	if early {
		outside = invalid
		if why != "" {
			outside = errors.New(why)
		}
	}
	result := map[string]TestOutcome{}
	for test, section := range sections {
		var cause error
		if failedRoots[test] {
			cause = runErr
		}
		status, detail := judge(section, test, cause)
		// No user text, subtest labels, filenames or raw process errors leave memory.
		reason := map[string]string{Failed: "a test or its cleanup failed", Missing: "no complete test report", Skipped: "a test or subtest skipped", Blocked: "a test prerequisite was unavailable"}[status]
		if status == Blocked {
			if safe := safeBlockedReason(detail); safe != "" {
				reason = safe
			}
		}
		result[test] = TestOutcome{Test: test, Status: status, Reason: reason, DurationMS: took[test]}
	}
	for _, test := range selected {
		switch _, ended := sections[test]; {
		case ended:
		case test == root:
			result[test] = TestOutcome{Test: test, Status: Failed, Reason: "running when the program ended: " + outside.Error()}
		default:
			result[test] = TestOutcome{Test: test, Status: Missing, Reason: "not started: " + outside.Error()}
		}
	}
	return result, outside
}
