package ios

import (
	"fmt"
	"io"
	"math"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"
)

// A matcher is an event name, or an object with "event" plus fields that must match.
type matcher any

type coverageRule struct {
	name, kind string
	matchers   []matcher // all, any
	names      []string  // sameSession; positiveAfter reset; sessionEnds seen
	trigger    matcher   // startsAfter
	mark, then string    // positiveAfter mark/then; startsAfter request/started
	field, end string
}

// TraceSummaryConfig says which events of an app's trace prove which surface.
type TraceSummaryConfig struct {
	title, successEvent               string
	resultEvents, localEnginePrefixes []string
	coverage                          []coverageRule
}

// TraceGates are the evidence gates of one summary; a nil number is no gate.
type TraceGates struct {
	AfterEventIndex         *float64
	MaxAgeMinutes           *float64
	MaxTranscriptionTotalMs *float64
	MinTranscriptionChars   *float64
	RequireLocalModelEngine bool
	Require                 []string
	ReportMD                string
}

func (f *fields) matcher(value any, name string) matcher {
	if s, ok := value.(string); ok {
		return s
	}
	object := f.object(value, name)
	f.text(object.Get("event"), name+".event")
	return object
}

// ParseTraceSummaryConfig reads the traceSummary section.
func ParseTraceSummaryConfig(section any) (TraceSummaryConfig, error) {
	f := &fields{}
	root := f.object(section, "traceSummary")
	config := TraceSummaryConfig{
		title:               f.text(root.Get("title"), "traceSummary.title"),
		successEvent:        f.text(root.Get("successEvent"), "traceSummary.successEvent"),
		resultEvents:        f.texts(root.Get("resultEvents"), "traceSummary.resultEvents"),
		localEnginePrefixes: f.texts(root.Get("localEnginePrefixes"), "traceSummary.localEnginePrefixes"),
	}
	coverage := f.object(root.Get("coverage"), "traceSummary.coverage")
	for _, name := range coverage.Keys() {
		at := "traceSummary.coverage." + name
		source := f.object(coverage.Get(name), at)
		rule := coverageRule{name: name}
		for _, kind := range []string{"all", "any", "sameSession", "positiveAfter", "startsAfter", "sessionEnds"} {
			if _, ok := source.Lookup(kind); ok {
				rule.kind = kind
				break
			}
		}
		value := source.Get(rule.kind)
		at += "." + rule.kind
		switch rule.kind {
		case "all", "any":
			for _, item := range f.list(value, at) {
				rule.matchers = append(rule.matchers, f.matcher(item, at))
			}
			// An empty "all" holds for every trace, empty or not: refuse it rather than cover.
			if rule.kind == "all" && len(rule.matchers) == 0 {
				f.fail(at, "a non-empty list of matchers")
			}
		case "sameSession":
			rule.names = f.texts(value, at)
		case "positiveAfter":
			o := f.object(value, at)
			rule.names = f.texts(o.Get("reset"), at+".reset")
			rule.mark = f.text(o.Get("mark"), at+".mark")
			rule.then = f.text(o.Get("then"), at+".then")
			rule.field = f.text(o.Get("field"), at+".field")
		case "startsAfter":
			o := f.object(value, at)
			rule.trigger = f.matcher(o.Get("trigger"), at+".trigger")
			rule.mark = f.text(o.Get("request"), at+".request")
			rule.then = f.text(o.Get("started"), at+".started")
		case "sessionEnds":
			o := f.object(value, at)
			rule.names = f.texts(o.Get("seen"), at+".seen")
			rule.end = f.text(o.Get("end"), at+".end")
		default:
			f.fail("traceSummary.coverage."+name, "a known rule")
		}
		config.coverage = append(config.coverage, rule)
	}
	return config, f.err
}

func loadTraceEvents(data, path string) ([]*Object, error) {
	events := []*Object{}
	for index, line := range splitLines(data) {
		if jsTrim(line) == "" {
			continue
		}
		value, err := ParseJSON([]byte(line))
		if err != nil {
			// A copy of an appending file can start mid-row: only a non-object first line is dropped.
			if index == 0 && !strings.HasPrefix(jsTrim(line), "{") {
				continue
			}
			return nil, fmt.Errorf("Invalid JSONL at %s:%d: %w", path, index+1, err)
		}
		object, ok := value.(*Object)
		if !ok {
			return nil, fmt.Errorf("Invalid trace event at %s:%d: expected object", path, index+1)
		}
		events = append(events, object)
	}
	return events, nil
}

func matches(event *Object, m matcher) bool {
	if name, ok := m.(string); ok {
		return isText(event, "event", name)
	}
	want := m.(*Object)
	for _, key := range want.Keys() {
		got, present := event.Lookup(key)
		if !jsSame(got, present, want.Get(key), true) {
			return false
		}
	}
	return true
}

func sessionID(event *Object) string {
	id, _ := event.Get("session_id").(string)
	return id
}

// namesInOrder reports whether the events of one session carry every name, in order.
func namesInOrder(events []*Object, session string, names []string) bool {
	if len(names) == 0 {
		return false
	}
	index := 0
	for _, event := range events {
		if index < len(names) && sessionID(event) == session && isText(event, "event", names[index]) {
			index++
		}
	}
	return index == len(names)
}

func covers(events []*Object, rule coverageRule) bool {
	seen := func(m matcher) bool {
		return slices.ContainsFunc(events, func(event *Object) bool { return matches(event, m) })
	}
	switch rule.kind {
	case "all":
		return !slices.ContainsFunc(rule.matchers, func(m matcher) bool { return !seen(m) })
	case "any":
		return slices.ContainsFunc(rule.matchers, seen)
	case "sameSession":
		// One session must carry every name in order; any session that does covers the rule.
		tried := map[string]bool{}
		for _, event := range events {
			session := sessionID(event)
			if session == "" || tried[session] {
				continue
			}
			tried[session] = true
			if namesInOrder(events, session, rule.names) {
				return true
			}
		}
	case "positiveAfter":
		marked := ""
		for _, event := range events {
			switch {
			case isOneOf(event, "event", rule.names):
				marked = ""
			case isText(event, "event", rule.mark):
				marked = sessionID(event)
			case isText(event, "event", rule.then) && marked != "":
				count, ok := event.Get(rule.field).(float64)
				if ok && sessionID(event) == marked && count == math.Trunc(count) && count > 0 {
					return true
				}
			}
		}
	case "startsAfter":
		triggered, active := false, ""
		for _, event := range events {
			switch {
			case !triggered:
				triggered = matches(event, rule.trigger)
			case isText(event, "event", rule.mark):
				active = sessionID(event)
			case isText(event, "event", rule.then) && active != "":
				return sessionID(event) == active
			}
		}
	case "sessionEnds":
		sessions := make([]map[string]bool, len(rule.names))
		for i := range sessions {
			sessions[i] = map[string]bool{}
		}
		for _, event := range events {
			session := sessionID(event)
			if session == "" {
				continue
			}
			name, isName := event.Get("event").(string)
			at := -1
			if isName {
				at = slices.Index(rule.names, name)
			}
			if at >= 0 {
				sessions[at][session] = true
			} else if isName && name == rule.end &&
				!slices.ContainsFunc(sessions, func(set map[string]bool) bool { return !set[session] }) {
				return true
			}
		}
	}
	return false
}

var (
	failureMarker = regexp.MustCompile(`(_failed|_denied|_blocked_disabled)$`)
	datePrefix    = regexp.MustCompile(`^\d{4}-\d{2}-\d{2}`)
	reported      = []string{"engine", "reason", "recording_ms", "decode_ms", "polish_ms", "total_ms", "chars", "error"}
)

// parseTimestamp reads the ISO forms a trace carries; a time without a zone is local, a date alone is UTC.
func parseTimestamp(s string) (time.Time, bool) {
	for _, layout := range []string{time.RFC3339, "2006-01-02T15:04:05Z0700", "2006-01-02T15:04Z07:00", "2006-01-02 15:04:05Z07:00", "2006-01-02 15:04:05Z0700"} {
		if at, err := time.Parse(layout, s); err == nil {
			return at, true
		}
	}
	for _, layout := range []string{"2006-01-02T15:04:05", "2006-01-02T15:04", "2006-01-02 15:04:05", "2006-01-02 15:04"} {
		if at, err := time.ParseInLocation(layout, s, time.Local); err == nil {
			return at, true
		}
	}
	at, err := time.Parse("2006-01-02", s)
	return at, err == nil
}

func yesNo(value bool) string {
	if value {
		return "yes"
	}
	return "no"
}

// SummarizeTrace prints the summary and returns the exit code: 0 pass, 1 a gate failed, 2 the input
// could not be used. An error (a bad row, an unreadable file or report) is a failure too.
func SummarizeTrace(path string, config TraceSummaryConfig, gates TraceGates, stdout, stderr io.Writer, now time.Time) (int, error) {
	out := func(format string, args ...any) { fmt.Fprintf(stdout, format+"\n", args...) }
	problem := func(format string, args ...any) { fmt.Fprintf(stderr, format+"\n", args...) }

	surfaces := []string{}
	for _, rule := range config.coverage {
		surfaces = append(surfaces, rule.name)
	}
	unknown := []string{}
	for _, name := range gates.Require {
		if !slices.Contains(surfaces, name) {
			unknown = append(unknown, name)
		}
	}
	if len(unknown) > 0 {
		problem("Unknown --require surface: %s (choose from %s)", strings.Join(unknown, ", "), strings.Join(surfaces, ", "))
		return 2, nil
	}
	if _, err := os.Stat(path); err != nil {
		problem("Trace file not found: %s", path)
		return 2, nil
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return 1, err
	}
	all, err := loadTraceEvents(string(data), path)
	if err != nil {
		return 1, err
	}
	events, baseline := all, ""
	if after := gates.AfterEventIndex; after != nil {
		if *after < 0 || *after > float64(len(all)) {
			problem("Invalid --after-event-index %s; trace has %d events", jsNumber(*after), len(all))
			return 2, nil
		}
		events = all[int(*after):]
		baseline = fmt.Sprintf("Baseline: ignored first %s of %d events", jsNumber(*after), len(all))
	}

	counts := map[string]int{}
	names := []string{}
	for _, event := range events {
		name := "<missing>"
		if value := event.Get("event"); value != nil {
			name = jsString(value, true)
		}
		if counts[name] == 0 {
			names = append(names, name)
		}
		counts[name]++
	}
	slices.Sort(names)
	stamp := func(index int) string {
		if len(events) == 0 {
			return "none"
		}
		if value := events[index].Get("timestamp"); value != nil {
			return jsString(value, true)
		}
		return "unknown"
	}
	first, last := stamp(0), stamp(len(events)-1)
	failures := []string{}
	failf := func(format string, args ...any) { failures = append(failures, fmt.Sprintf(format, args...)) }

	out("Dogfood trace summary: %d events", len(events))
	if baseline != "" {
		out("%s", baseline)
	}
	out("Window: %s -> %s", first, last)
	out("Events:")
	for _, name := range names {
		out("  %s: %d", name, counts[name])
	}

	var latest, success *Object
	for _, event := range slices.Backward(events) {
		if latest == nil && isOneOf(event, "event", config.resultEvents) {
			latest = event
		}
		if success == nil && isText(event, "event", config.successEvent) {
			success = event
		}
	}
	latestFields := []string{}
	if latest != nil {
		parts := []string{}
		for _, field := range append([]string{"event"}, reported...) {
			if _, ok := latest.Lookup(field); ok {
				latestFields = append(latestFields, field)
				parts = append(parts, field+"="+text(latest, field))
			}
		}
		out("Latest transcription: %s", strings.Join(parts, ", "))
	}

	covered := map[string]bool{}
	out("Coverage:")
	for _, rule := range config.coverage {
		covered[rule.name] = covers(events, rule)
		out("  %s: %s", rule.name, yesNo(covered[rule.name]))
	}

	markers := []string{}
	for _, name := range names {
		if failureMarker.MatchString(name) {
			markers = append(markers, name)
		}
	}
	if len(markers) > 0 {
		out("Failure markers:")
		for _, name := range markers {
			out("  %s: %d", name, counts[name])
		}
	}

	if limit := gates.MaxAgeMinutes; limit != nil {
		if len(events) == 0 {
			failf("No retained events found for age gate")
		} else {
			value, _ := events[len(events)-1].Get("timestamp").(string)
			at, ok := parseTimestamp(value)
			if !ok || !datePrefix.MatchString(value) {
				failf("Latest retained event has no parseable timestamp")
			} else {
				age := float64(now.UnixMilli()-at.UnixMilli()) / 60_000
				out("Latest retained event age: %s minutes", jsFixed(age, 1))
				if age > *limit {
					failf("Latest retained event is older than %s minutes", jsNumber(*limit))
				}
			}
		}
	}

	integerGate := func(field, gate string, check func(float64)) {
		if success == nil {
			failf("No successful %s event found for %s gate", config.successEvent, gate)
			return
		}
		value, ok := success.Get(field).(float64)
		if !ok || value != math.Trunc(value) {
			failf("Latest successful transcription has no integer %s", field)
			return
		}
		out("Latest successful transcription %s: %s", field, jsNumber(value))
		check(value)
	}
	if limit := gates.MaxTranscriptionTotalMs; limit != nil {
		integerGate("total_ms", "latency", func(ms float64) {
			if ms > *limit {
				failf("Latest successful transcription total_ms exceeds %s", jsNumber(*limit))
			}
		})
	}
	if limit := gates.MinTranscriptionChars; limit != nil {
		integerGate("chars", "character", func(chars float64) {
			if chars < *limit {
				failf("Latest successful transcription chars below %s", jsNumber(*limit))
			}
		})
	}

	if gates.RequireLocalModelEngine {
		if success == nil {
			failf("No successful %s event found for local model engine gate", config.successEvent)
		} else {
			engine, ok := success.Get("engine").(string)
			local := ok && slices.ContainsFunc(config.localEnginePrefixes, func(prefix string) bool { return strings.HasPrefix(engine, prefix) })
			if local {
				out("Latest successful transcription engine: %s", engine)
			} else {
				shown := "<missing>"
				if value := success.Get("engine"); value != nil {
					shown = jsString(value, true)
				}
				failf("Latest successful transcription engine is not a local model: %s", shown)
			}
		}
	}

	missing := []string{}
	for _, name := range gates.Require {
		if !covered[name] {
			missing = append(missing, name)
		}
	}
	if len(missing) > 0 {
		failf("Missing required coverage: %s", strings.Join(missing, ", "))
	}

	if gates.ReportMD != "" {
		status := "PASS"
		if len(failures) > 0 {
			status = "FAIL"
		}
		lines := []string{"# " + config.title, "", "Status: " + status, "Trace: `" + path + "`", fmt.Sprintf("Events: %d", len(events))}
		add := func(more ...string) { lines = append(lines, more...) }
		if baseline != "" {
			add(baseline)
		}
		add("Window: " + first + " -> " + last)
		add("", "## Coverage", "", "| Surface | Covered |", "|---|---|")
		for _, rule := range config.coverage {
			add(fmt.Sprintf("| `%s` | %s |", rule.name, yesNo(covered[rule.name])))
		}
		if len(gates.Require) > 0 {
			add("", "## Required Gates", "", "| Surface | Result |", "|---|---|")
			for _, name := range gates.Require {
				result := "fail"
				if covered[name] {
					result = "pass"
				}
				add(fmt.Sprintf("| `%s` | %s |", name, result))
			}
		}
		if latest != nil {
			add("", "## Latest Transcription", "")
			for _, field := range latestFields {
				add(fmt.Sprintf("- `%s`: %s", field, text(latest, field)))
			}
		}
		add("", "## Events", "", "| Event | Count |", "|---|---:|")
		for _, name := range names {
			add(fmt.Sprintf("| `%s` | %d |", name, counts[name]))
		}
		if len(markers) > 0 {
			add("", "## Failure Markers", "")
			for _, name := range markers {
				add(fmt.Sprintf("- `%s`: %d", name, counts[name]))
			}
		}
		if len(failures) > 0 {
			add("", "## Gate Failures", "")
			for _, failure := range failures {
				add("- " + failure)
			}
		}
		if err := os.MkdirAll(filepath.Dir(gates.ReportMD), 0o777); err != nil {
			return 1, err
		}
		if err := os.WriteFile(gates.ReportMD, []byte(strings.Join(lines, "\n")+"\n"), 0o666); err != nil {
			return 1, err
		}
		out("Dogfood report written to %s", gates.ReportMD)
	}

	for _, failure := range failures {
		problem("%s", failure)
	}
	if len(failures) > 0 {
		return 1, nil
	}
	return 0, nil
}
