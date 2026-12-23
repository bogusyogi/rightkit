// Package conformance runs a product's shipped surfaces and reports whether
// they behave as they say. Two profiles: the MCP server (tools probed over
// stdio) and the command-line program (help, version, rejection of bad input).
//
// Probes run against the artifact, in an isolated environment, and only call
// a tool the server declares read-only or the manifest names. A tool that was
// not probed, an empty tool list, and a schema the validator could not fully
// check all give "unproven", never "pass".
package conformance

import (
	"encoding/json"
	"fmt"
	"math"
	"sort"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/ax/internal/artifact"
	"github.com/bogusyogi/rightkit/ax/internal/manifest"
	"github.com/bogusyogi/rightkit/ax/internal/mcp"
	"github.com/bogusyogi/rightkit/ax/internal/redact"
	"github.com/bogusyogi/rightkit/ax/internal/schema"
	"github.com/bogusyogi/rightkit/ax/internal/verdict"
)

// Row and check statuses.
const (
	StatusPass        = "pass"
	StatusFail        = "fail"
	StatusSkipped     = "skipped-pending" // nothing to check here, by the tool's own declaration
	StatusUninspected = "uninspected"     // could have been checked and was not
	StatusUnproven    = "unproven"        // checked, with something the checker could not verify
)

// UnknownField is the property the unknown-field probe adds.
const UnknownField = "__right_ax_unknown_field__"

// Probe is one tools/call and what it showed.
type Probe struct {
	Kind              string  `json:"kind"`
	Status            string  `json:"status"`
	ResultKind        string  `json:"resultKind"`
	Code              *string `json:"code"`
	StructuredContent any     `json:"structuredContent"`
	Detail            string  `json:"detail"`
	Sample            *string `json:"sample"`
	DurationMs        int64   `json:"durationMs"`
}

// Check is one verdict about a row that is not a single call.
type Check struct {
	Status      string   `json:"status"`
	Reason      string   `json:"reason"`
	Errors      []string `json:"errors,omitempty"`
	Unsupported []string `json:"unsupported,omitempty"`
}

// Row is everything learned about one tool.
type Row struct {
	Tool         string           `json:"tool"`
	Probed       bool             `json:"probed"`
	InputSchema  any              `json:"inputSchema"`
	OutputSchema any              `json:"outputSchema"`
	Probes       []Probe          `json:"probes"`
	Checks       map[string]Check `json:"checks"`
	Status       string           `json:"status"`
	Reasons      []string         `json:"reasons"`
}

// StackEntry is a raw stack trace seen in a tool result or on stderr.
type StackEntry struct {
	Tool   string         `json:"tool,omitempty"`
	Probe  string         `json:"probe,omitempty"`
	Source string         `json:"source,omitempty"`
	Hits   []mcp.StackHit `json:"hits"`
}

// ServerInfo is the bound server command and how it ended.
type ServerInfo struct {
	Command    string   `json:"command"`
	Args       []string `json:"args"`
	Cwd        string   `json:"cwd"`
	ExitCode   *int     `json:"exitCode"`
	ExitSignal string   `json:"exitSignal,omitempty"`
}

// MCPReport is the MCP profile's result.
type MCPReport struct {
	Artifact       *artifact.Artifact `json:"artifact"`
	Server         *ServerInfo        `json:"server"`
	Initialize     *mcp.Initialize    `json:"initialize"`
	Resources      *mcp.ListSummary   `json:"resources"`
	Prompts        *mcp.ListSummary   `json:"prompts"`
	ProtocolIssues []string           `json:"protocolIssues"`
	ToolCount      int                `json:"toolCount"`
	ProbedCount    int                `json:"probedCount"`
	Rows           []Row              `json:"rows"`
	RawStackTraces []StackEntry       `json:"rawStackTraces"`
	Totals         map[string]int     `json:"totals"`
	Fatal          *verdict.Fatal     `json:"fatal"`
	Unproven       []string           `json:"unproven"` // why the verdict is not a pass, when nothing failed
	Verdict        verdict.Verdict    `json:"verdict"`
}

func stringSlice(value any) []string {
	items, _ := value.([]any)
	out := make([]string, 0, len(items))
	for _, item := range items {
		if text, ok := item.(string); ok {
			out = append(out, text)
		}
	}
	return out
}

func wholeNumber(value any) (int, bool) {
	n, ok := value.(float64)
	if !ok || n != math.Trunc(n) {
		return 0, false
	}
	return int(n), true
}

func semanticValue(kind string, s map[string]any) (any, bool) {
	switch kind {
	case "string":
		minimum, _ := wholeNumber(s["minLength"])
		if minimum < 0 {
			minimum = 0
		}
		maximum, bounded := wholeNumber(s["maxLength"])
		if bounded && minimum > maximum {
			return nil, false
		}
		text := "conformance-probe"
		if bounded && len(text) > maximum {
			text = text[:maximum]
		}
		for len(text) < minimum {
			text += "x"
		}
		return text, true
	case "integer", "number":
		minimum, hasMinimum := s["minimum"].(float64)
		if !hasMinimum {
			minimum = 1
		}
		maximum, hasMaximum := s["maximum"].(float64)
		if !hasMaximum {
			maximum = 100
		}
		candidate := math.Max(minimum, 1)
		if kind == "integer" {
			candidate = math.Ceil(candidate)
		}
		if candidate <= maximum {
			return candidate, true
		}
		return nil, false
	case "boolean":
		return true, true
	case "null":
		return nil, true
	}
	return nil, false
}

// schemaValue builds one value a schema accepts, or reports that it cannot.
func schemaValue(node any) (any, bool) {
	s, ok := node.(map[string]any)
	if !ok {
		return nil, false
	}
	if value, present := s["const"]; present {
		return value, true
	}
	if options, ok := s["enum"].([]any); ok && len(options) > 0 {
		return options[0], true
	}
	for _, key := range []string{"anyOf", "oneOf"} {
		branches, ok := s[key].([]any)
		if !ok {
			continue
		}
		for _, branch := range branches {
			if value, built := schemaValue(branch); built {
				return value, true
			}
		}
		return nil, false
	}
	var kinds []string
	switch declared := s["type"].(type) {
	case string:
		kinds = []string{declared}
	case []any:
		kinds = stringSlice(declared)
	default:
		if s["properties"] != nil || s["required"] != nil {
			kinds = []string{"object"}
		} else if s["items"] != nil {
			kinds = []string{"array"}
		}
	}
	for _, kind := range kinds {
		switch kind {
		case "object":
			value := map[string]any{}
			properties, _ := s["properties"].(map[string]any)
			for _, name := range stringSlice(s["required"]) {
				child, built := schemaValue(properties[name])
				if !built {
					return nil, false
				}
				value[name] = child
			}
			return value, true
		case "array":
			minimum, _ := wholeNumber(s["minItems"])
			if minimum <= 0 {
				return []any{}, true
			}
			item, built := schemaValue(s["items"])
			if !built {
				return nil, false
			}
			items := make([]any, minimum)
			for index := range items {
				items[index] = item
			}
			return items, true
		}
		if value, built := semanticValue(kind, s); built {
			return value, true
		}
	}
	return nil, false
}

func cloneArgs(args map[string]any) map[string]any {
	data, err := json.Marshal(args)
	if err != nil {
		return map[string]any{}
	}
	var out map[string]any
	if json.Unmarshal(data, &out) != nil || out == nil {
		return map[string]any{}
	}
	return out
}

// BuildValidArgs returns arguments meant to satisfy the tool's own input
// schema: the manifest's example when there is one, otherwise a value for
// each required property the builder can construct.
func BuildValidArgs(tool mcp.Tool, example map[string]any) map[string]any {
	if example != nil {
		return cloneArgs(example)
	}
	properties, _ := tool.InputSchema["properties"].(map[string]any)
	args := map[string]any{}
	for _, name := range stringSlice(tool.InputSchema["required"]) {
		sub, declared := properties[name]
		if !declared {
			continue
		}
		if value, built := schemaValue(sub); built {
			args[name] = value
		}
	}
	return args
}

func declaredRequired(tool mcp.Tool) []string {
	properties, _ := tool.InputSchema["properties"].(map[string]any)
	var out []string
	for _, name := range stringSlice(tool.InputSchema["required"]) {
		if _, declared := properties[name]; declared {
			out = append(out, name)
		}
	}
	return out
}

func omitRequired(args map[string]any, tool mcp.Tool) map[string]any {
	next := cloneArgs(args)
	for _, name := range stringSlice(tool.InputSchema["required"]) {
		delete(next, name)
	}
	return next
}

type outcome struct {
	status string
	detail string
	sample string
}

func rejection(c mcp.Classification) (outcome, bool) {
	switch c.Kind {
	case "typed-error", "jsonrpc-error":
		return outcome{status: StatusPass, detail: "rejected with typed stable-code error " + c.Code}, true
	case "stack-trace":
		return outcome{status: StatusFail, detail: "raw stack trace in tool result"}, true
	case "input-required":
		return outcome{status: StatusSkipped, detail: "server asked for more input instead of answering; right-ax does not supply it"}, true
	case "untyped-error":
		return outcome{status: StatusFail, detail: "untyped error", sample: c.Sample}, true
	}
	return outcome{}, false
}

// EvaluateProbe turns what a call returned into a probe status.
func EvaluateProbe(kind string, c mcp.Classification, tool mcp.Tool) (status, detail, sample string) {
	result := evaluate(kind, c, tool)
	return result.status, result.detail, result.sample
}

func evaluate(kind string, c mcp.Classification, tool mcp.Tool) outcome {
	switch kind {
	case "valid-args":
		// valid-args is built to satisfy the tool's own advertised required
		// fields. An error in response means the tool rejects a call it
		// should accept. A tool that cannot take a generic value needs a
		// documented example, not credit for rejecting every call.
		switch c.Kind {
		case "success":
			return outcome{status: StatusPass, detail: "schema-valid result"}
		case "stack-trace":
			return outcome{status: StatusFail, detail: "raw stack trace in tool result"}
		case "input-required":
			return outcome{status: StatusSkipped, detail: "server asked for more input instead of answering; right-ax does not supply it"}
		case "typed-error", "jsonrpc-error":
			sample := c.Sample
			if sample == "" {
				sample = c.Message
			}
			return outcome{status: StatusFail, detail: fmt.Sprintf("server rejected a call built to satisfy its own advertised required-argument schema (typed-code error %s)", c.Code), sample: sample}
		}
		return outcome{status: StatusFail, detail: "untyped error", sample: c.Sample}
	case "missing-required":
		if c.Kind == "success" {
			return outcome{status: StatusFail, detail: "server accepted call missing required arguments"}
		}
		if result, ok := rejection(c); ok {
			return result
		}
	case "unknown-field":
		// A tool that advertises additionalProperties:false and then accepts
		// an unknown field is not enforcing its own schema. A tool that
		// never declared it made no promise to break.
		if c.Kind == "success" {
			if strict, isBool := tool.InputSchema["additionalProperties"].(bool); isBool && !strict {
				return outcome{status: StatusFail, detail: "inputSchema declares additionalProperties:false but the server accepted a call containing an unknown field"}
			}
			return outcome{status: StatusPass, detail: "unknown field tolerated: success result (inputSchema does not declare additionalProperties:false)"}
		}
		if result, ok := rejection(c); ok {
			return result
		}
	}
	return outcome{status: StatusFail, detail: "unknown probe kind or result " + kind + "/" + c.Kind}
}

func optional(text string) *string {
	if text == "" {
		return nil
	}
	return &text
}

func rowAggregate(row *Row) {
	type item struct{ kind, status, reason string }
	var items []item
	for _, probe := range row.Probes {
		reason := probe.Detail
		if reason == "" && probe.Sample != nil {
			reason = *probe.Sample
		}
		items = append(items, item{"probe " + probe.Kind, probe.Status, reason})
	}
	names := make([]string, 0, len(row.Checks))
	for name := range row.Checks {
		names = append(names, name)
	}
	sort.Strings(names)
	for _, name := range names {
		check := row.Checks[name]
		reason := check.Reason
		if reason == "" && len(check.Errors) > 0 {
			reason = strings.Join(check.Errors, "; ")
		}
		items = append(items, item{"check " + name, check.Status, reason})
	}
	row.Reasons = []string{}
	for _, status := range []string{StatusFail, StatusUninspected, StatusUnproven, StatusSkipped} {
		for _, entry := range items {
			if entry.status == status {
				row.Reasons = append(row.Reasons, entry.kind+": "+entry.reason)
			}
		}
		if len(row.Reasons) > 0 {
			row.Status = status
			return
		}
	}
	row.Status = StatusPass
}

func mayProbe(tool mcp.Tool, surface *manifest.MCP) (bool, string) {
	if tool.ReadOnly() {
		return true, ""
	}
	for _, name := range surface.ProbeTools {
		if name == tool.Name {
			return true, ""
		}
	}
	return false, "not probed: the tool does not declare annotations.readOnlyHint:true and is not named in surfaces.mcp.probeTools, so calling it could change something"
}

func probeTool(session *mcp.Session, tool mcp.Tool, m *manifest.Manifest, report *MCPReport) Row {
	row := Row{Tool: tool.Name, Probed: true, Probes: []Probe{}, Checks: map[string]Check{}}
	if tool.InputSchema != nil {
		row.InputSchema = tool.InputSchema
	}
	if tool.OutputSchema != nil {
		row.OutputSchema = tool.OutputSchema
	}
	validArgs := BuildValidArgs(tool, m.Ax.ConformanceExamples[tool.Name])
	unknown := cloneArgs(validArgs)
	unknown[UnknownField] = "probe"
	type plan struct {
		kind string
		args map[string]any
		skip string
	}
	plans := []plan{{kind: "valid-args", args: validArgs}, {kind: "missing-required", args: omitRequired(validArgs, tool)}, {kind: "unknown-field", args: unknown}}
	if len(declaredRequired(tool)) == 0 {
		plans[1].skip = "tool declares no required input properties"
	}
	var gaps []string
	stackSeen := false
	for _, planned := range plans {
		if planned.skip != "" {
			row.Probes = append(row.Probes, Probe{Kind: planned.kind, Status: StatusSkipped, ResultKind: "not-called", Detail: planned.skip})
			continue
		}
		started := time.Now()
		response, err := session.Call(tool.Name, planned.args)
		if err != nil {
			row.Probes = append(row.Probes, Probe{Kind: planned.kind, Status: StatusFail, ResultKind: "client-error", Detail: redact.Text(err.Error()), DurationMs: time.Since(started).Milliseconds()})
			continue
		}
		classified := mcp.Classify(response)
		result := evaluate(planned.kind, classified, tool)
		if classified.Kind == "stack-trace" {
			stackSeen = true
			report.RawStackTraces = append(report.RawStackTraces, StackEntry{Tool: tool.Name, Probe: planned.kind, Hits: classified.Stack})
		}
		if classified.Kind == "typed-error" {
			for _, gap := range classified.ContractGaps {
				gaps = append(gaps, planned.kind+": "+gap)
			}
		}
		sample := result.sample
		if sample == "" {
			sample = classified.Sample
		}
		probe := Probe{Kind: planned.kind, Status: result.status, ResultKind: classified.Kind, Code: optional(classified.Code), Detail: result.detail, Sample: optional(sample), DurationMs: time.Since(started).Milliseconds()}
		if classified.Kind == "success" {
			probe.StructuredContent = classified.StructuredContent
		}
		row.Probes = append(row.Probes, probe)
	}

	switch {
	case tool.OutputSchema == nil:
		row.Checks["structuredContentValidation"] = Check{Status: StatusSkipped, Reason: "tool advertises no outputSchema"}
	default:
		var structured any
		for _, probe := range row.Probes {
			if probe.StructuredContent != nil {
				structured = probe.StructuredContent
				break
			}
		}
		if structured == nil {
			row.Checks["structuredContentValidation"] = Check{Status: StatusSkipped, Reason: "no tool call returned structuredContent"}
			break
		}
		checked := schema.Validate(structured, tool.OutputSchema)
		switch {
		case !checked.Valid:
			row.Checks["structuredContentValidation"] = Check{Status: StatusFail, Reason: "structuredContent does not match advertised outputSchema", Errors: checked.Errors}
		case len(checked.Unsupported) > 0:
			row.Checks["structuredContentValidation"] = Check{Status: StatusUnproven, Reason: "outputSchema uses keywords right-ax cannot check: " + strings.Join(checked.Unsupported, ", "), Unsupported: checked.Unsupported}
		default:
			row.Checks["structuredContentValidation"] = Check{Status: StatusPass, Reason: "structuredContent matches advertised outputSchema"}
		}
	}
	if stackSeen {
		row.Checks["rawStackTrace"] = Check{Status: StatusFail, Reason: "raw stack trace in tool result"}
	} else {
		row.Checks["rawStackTrace"] = Check{Status: StatusPass, Reason: "no raw stack traces"}
	}
	if len(gaps) > 0 {
		row.Checks["typedErrorContract"] = Check{Status: StatusFail, Reason: "a typed error lacks part of {code, retryable, remediation}", Errors: gaps}
	} else {
		row.Checks["typedErrorContract"] = Check{Status: StatusPass, Reason: "every typed error seen carries code, retryable and remediation"}
	}
	rowAggregate(&row)
	return row
}

// RunMCP probes the manifest's MCP server from the artifact.
func RunMCP(m *manifest.Manifest, bound *artifact.Artifact, timeout time.Duration) *MCPReport {
	report := &MCPReport{Artifact: bound, ProtocolIssues: []string{}, Rows: []Row{}, RawStackTraces: []StackEntry{}, Totals: map[string]int{StatusPass: 0, StatusFail: 0, StatusSkipped: 0}, Unproven: []string{}, Verdict: verdict.Fail}
	surface := m.Surfaces.MCP
	command, err := bound.Bind("MCP", surface.Command, surface.Args, surface.Cwd)
	if err != nil {
		report.Fatal = &verdict.Fatal{Code: "invalid_artifact", Message: redact.Text(err.Error())}
		return report
	}
	report.Server = &ServerInfo{Command: command.Command, Args: command.Args, Cwd: command.Cwd}

	session, err := mcp.Open(mcp.Options{Command: command.Command, Args: command.Args, Cwd: command.Cwd, Timeout: timeout, PassEnv: surface.PassEnv, ListResourcesAndPrompts: true})
	if err != nil {
		report.Fatal = &verdict.Fatal{Code: "server_unreachable", Message: redact.Text(err.Error())}
		return report
	}
	report.Initialize = &session.Initialize
	report.Resources = session.Resources
	report.Prompts = session.Prompts
	report.ProtocolIssues = session.ProtocolIssues
	report.ToolCount = len(session.Tools)

	// An error on tools/list must never become "zero tools, nothing failed".
	switch {
	case session.Initialize.Status != "pass":
		report.Fatal = &verdict.Fatal{Code: "initialize_failed", Message: "the server did not complete protocol detection: " + redact.Text(compactJSON(session.Initialize.Error))}
	case session.ToolsListError != nil:
		report.Fatal = &verdict.Fatal{Code: "tools_list_failed", Message: "tools/list returned an error: " + redact.Text(compactJSON(session.ToolsListError))}
	}
	if report.Fatal == nil {
		for _, tool := range session.Tools {
			allowed, why := mayProbe(tool, surface)
			if !allowed {
				row := Row{Tool: tool.Name, Probes: []Probe{}, Checks: map[string]Check{"probed": {Status: StatusUninspected, Reason: why}}}
				if tool.InputSchema != nil {
					row.InputSchema = tool.InputSchema
				}
				if tool.OutputSchema != nil {
					row.OutputSchema = tool.OutputSchema
				}
				rowAggregate(&row)
				report.Rows = append(report.Rows, row)
				continue
			}
			report.ProbedCount++
			report.Rows = append(report.Rows, probeTool(session, tool, m, report))
		}
	}

	exit := session.Close()
	report.Server.ExitCode = exit.Code
	report.Server.ExitSignal = exit.Signal
	if hits := mcp.FindStackTraces(session.Stderr()); len(hits) > 0 {
		for index := range hits {
			hits[index].Text = redact.Text(hits[index].Text)
		}
		report.RawStackTraces = append(report.RawStackTraces, StackEntry{Source: "stderr", Hits: hits})
	}
	for _, row := range report.Rows {
		for _, probe := range row.Probes {
			report.Totals[probe.Status]++
		}
	}
	report.Verdict = mcpVerdict(report)
	return report
}

func mcpVerdict(report *MCPReport) verdict.Verdict {
	if report.Fatal != nil || len(report.RawStackTraces) > 0 || len(report.ProtocolIssues) > 0 {
		return verdict.Fail
	}
	uninspected := 0
	unproven := 0
	for _, row := range report.Rows {
		switch row.Status {
		case StatusFail:
			return verdict.Fail
		case StatusUninspected:
			uninspected++
		case StatusUnproven:
			unproven++
		}
	}
	if len(report.Rows) == 0 {
		report.Unproven = append(report.Unproven, "tools/list returned zero tools; there is nothing to probe, so conformance cannot be established")
	}
	if uninspected > 0 {
		report.Unproven = append(report.Unproven, fmt.Sprintf("%d of %d tools were not probed", uninspected, len(report.Rows)))
	}
	if unproven > 0 {
		report.Unproven = append(report.Unproven, fmt.Sprintf("%d tools have a check right-ax could not complete", unproven))
	}
	if len(report.Unproven) > 0 {
		return verdict.Unproven
	}
	return verdict.Pass
}

func compactJSON(value any) string {
	data, err := json.Marshal(value)
	if err != nil {
		return fmt.Sprint(value)
	}
	return string(data)
}
