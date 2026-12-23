// Package report aggregates the gates into one scorecard: JSON, SARIF 2.1.0
// and Markdown. right-ax gates and reports and never signs off, so the
// top-level field is gateResult, not a verdict or a sign-off.
//
// gateResult says what happened, not what should block: "fail" when any rule
// or probe failed at any gate, whatever that gate's severity; otherwise
// "unproven" when a gate that ran could not establish a pass; otherwise
// "pass". A report-only severity changes how a gate's own status reads and
// never hides a failure.
//
// A gate's verdict field is a signal, never the only source: every gate's
// result is also scanned for any nested status of "fail" at any depth, so a
// contradictory or mis-computed verdict cannot turn a real failure into a pass.
package report

import (
	"encoding/json"
	"fmt"
	"sort"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/ax/internal/adversarial"
	"github.com/bogusyogi/rightkit/ax/internal/behavioral"
	"github.com/bogusyogi/rightkit/ax/internal/conformance"
	"github.com/bogusyogi/rightkit/ax/internal/manifest"
	"github.com/bogusyogi/rightkit/ax/internal/static"
	"github.com/bogusyogi/rightkit/ax/internal/verdict"
)

// Inputs are the raw gate results; nil means the gate did not run.
type Inputs struct {
	Static      *static.Report
	Conformance *conformance.Report
	Behavioral  *behavioral.Report
	Adversarial *adversarial.Report
}

// Past this depth the scan cannot prove the rest is clean, so it fails closed.
const maxLeafScanDepth = 256

func anyNestedStatusFails(node any, depth int) bool {
	if depth > maxLeafScanDepth {
		return true
	}
	switch value := node.(type) {
	case []any:
		for _, item := range value {
			if anyNestedStatusFails(item, depth+1) {
				return true
			}
		}
	case map[string]any:
		if status, _ := value["status"].(string); status == "fail" {
			return true
		}
		for _, item := range value {
			if anyNestedStatusFails(item, depth+1) {
				return true
			}
		}
	}
	return false
}

// generic turns a typed result into plain JSON values for the leaf scan.
func generic(result any) any {
	data, err := json.Marshal(result)
	if err != nil {
		return map[string]any{"status": "fail"}
	}
	var out any
	if json.Unmarshal(data, &out) != nil {
		return map[string]any{"status": "fail"}
	}
	return out
}

type gateState struct {
	ran      bool
	failed   bool
	unproven bool
	digest   string
}

func stateOf(ran bool, result any, fatal *verdict.Fatal, v verdict.Verdict, digest string) gateState {
	if !ran {
		return gateState{}
	}
	failed := fatal != nil || (v != verdict.Pass && v != verdict.Unproven) || anyNestedStatusFails(generic(result), 0)
	return gateState{ran: true, failed: failed, unproven: !failed && v == verdict.Unproven, digest: digest}
}

func (in Inputs) states() (staticState, conformanceState, behavioralState, adversarialState gateState) {
	if in.Static != nil {
		staticState = stateOf(true, in.Static, in.Static.Fatal, in.Static.Verdict, in.Static.ArtifactDigest)
	}
	if in.Conformance != nil {
		conformanceState = stateOf(true, in.Conformance, in.Conformance.Fatal, in.Conformance.Verdict, in.Conformance.ArtifactDigest)
	}
	if in.Behavioral != nil {
		behavioralState = stateOf(true, in.Behavioral, in.Behavioral.Fatal, in.Behavioral.Verdict, in.Behavioral.ArtifactDigest)
	}
	if in.Adversarial != nil {
		adversarialState = stateOf(true, in.Adversarial, in.Adversarial.Fatal, in.Adversarial.Verdict, in.Adversarial.ArtifactDigest)
	}
	return
}

type integrity struct {
	executed int
	digest   string
	fatal    *verdict.Fatal
}

// checkIntegrity refuses a report with no gate in it, and one whose gates
// ran against different artifacts.
func checkIntegrity(states ...gateState) integrity {
	out := integrity{}
	digests := map[string]bool{}
	for _, state := range states {
		if !state.ran {
			continue
		}
		out.executed++
		if strings.TrimSpace(state.digest) != "" {
			digests[state.digest] = true
		}
	}
	names := make([]string, 0, len(digests))
	for name := range digests {
		names = append(names, name)
	}
	sort.Strings(names)
	if len(names) > 0 {
		out.digest = names[0]
	}
	switch {
	case out.executed == 0:
		out.fatal = &verdict.Fatal{Code: "no_gates_executed", Message: "report contains no executed gates"}
	case len(names) > 1:
		out.fatal = &verdict.Fatal{Code: "artifact_digest_mismatch", Message: "executed artifact-bound gates reference different artifacts"}
	}
	return out
}

func gateStatus(state gateState, severity string) string {
	if !state.ran {
		return "not-run"
	}
	prefix := ""
	if severity == "report-only" {
		prefix = "report-only"
	}
	switch {
	case state.failed && prefix != "":
		return "report-only-failing"
	case state.failed:
		return "fail"
	case state.unproven && prefix != "":
		return "report-only-unproven"
	case state.unproven:
		return "unproven"
	case prefix != "":
		return "report-only"
	}
	return "pass"
}

// StaticSummary and the types below are the per-gate lines of the scorecard.
type StaticSummary struct {
	Severity  string `json:"severity"`
	Status    string `json:"status"`
	RuleCount int    `json:"ruleCount"`
	FailCount int    `json:"failCount"`
	ToolCount int    `json:"toolCount"`
}

type ConformanceSummary struct {
	Severity      string         `json:"severity"`
	Status        string         `json:"status"`
	ToolCount     int            `json:"toolCount"`
	ProbedCount   int            `json:"probedCount"`
	ProbeTotals   map[string]int `json:"probeTotals"`
	CLICheckCount int            `json:"cliCheckCount"`
	CLITotals     map[string]int `json:"cliTotals"`
}

type BehavioralSummary struct {
	Severity      string                 `json:"severity"`
	Status        string                 `json:"status"`
	ProvenBy      string                 `json:"provenBy"`
	ScenarioCount int                    `json:"scenarioCount"`
	Totals        map[string]int         `json:"totals"`
	PassPowerK    *behavioral.PassPowerK `json:"passPowerK"`
	Claim         string                 `json:"claim"`
}

type AdversarialSummary struct {
	Severity  string  `json:"severity"`
	Status    string  `json:"status"`
	CaseCount int     `json:"caseCount"`
	Digest    *string `json:"digest"`
}

type Gates struct {
	Static      StaticSummary      `json:"static"`
	Conformance ConformanceSummary `json:"conformance"`
	Behavioral  BehavioralSummary  `json:"behavioral"`
	Adversarial AdversarialSummary `json:"adversarial"`
}

type Digests struct {
	Artifact    *string `json:"artifact"`
	Matrix      *string `json:"matrix"`
	Scenarios   *string `json:"scenarios"`
	Adversarial *string `json:"adversarial"`
}

// Report is the scorecard.
type Report struct {
	SchemaVersion     int             `json:"schemaVersion"`
	GeneratedAt       string          `json:"generatedAt"`
	Gates             Gates           `json:"gates"`
	GateResult        verdict.Verdict `json:"gateResult"`
	Signoff           any             `json:"signoff"` // always null: right-ax never signs off
	Fatal             *verdict.Fatal  `json:"fatal"`
	Unproven          []string        `json:"unproven"`
	ExecutedGateCount int             `json:"executedGateCount"`
	Digests           Digests         `json:"digests"`
}

func optional(text string) *string {
	if text == "" {
		return nil
	}
	return &text
}

// Aggregate builds the scorecard from the gates that ran.
func Aggregate(m *manifest.Manifest, in Inputs) *Report {
	staticState, conformanceState, behavioralState, adversarialState := in.states()
	checked := checkIntegrity(staticState, conformanceState, behavioralState, adversarialState)
	report := &Report{SchemaVersion: 2, GeneratedAt: time.Now().UTC().Format(time.RFC3339), Fatal: checked.fatal, Unproven: []string{}, ExecutedGateCount: checked.executed}
	report.Digests.Artifact = optional(checked.digest)

	report.Gates.Static = StaticSummary{Severity: m.Severity("static", "hard"), Status: gateStatus(staticState, m.Severity("static", "hard"))}
	if in.Static != nil {
		report.Gates.Static.RuleCount = len(in.Static.Rules)
		report.Gates.Static.ToolCount = in.Static.ToolCount
		for _, rule := range in.Static.Rules {
			if rule.Status == "fail" {
				report.Gates.Static.FailCount++
			}
		}
		report.Unproven = append(report.Unproven, prefixed("static", in.Static.Unproven)...)
	}

	report.Gates.Conformance = ConformanceSummary{Severity: m.Severity("conformance", "hard"), Status: gateStatus(conformanceState, m.Severity("conformance", "hard")), ProbeTotals: map[string]int{}, CLITotals: map[string]int{}}
	if in.Conformance != nil {
		if profile := in.Conformance.MCP; profile != nil {
			report.Gates.Conformance.ToolCount = profile.ToolCount
			report.Gates.Conformance.ProbedCount = profile.ProbedCount
			report.Gates.Conformance.ProbeTotals = profile.Totals
			report.Unproven = append(report.Unproven, prefixed("conformance (MCP)", profile.Unproven)...)
		}
		if profile := in.Conformance.CLI; profile != nil {
			report.Gates.Conformance.CLICheckCount = len(profile.Checks)
			report.Gates.Conformance.CLITotals = profile.Totals
			report.Unproven = append(report.Unproven, prefixed("conformance (CLI)", profile.Unproven)...)
		}
	}

	provenBy := "not-run"
	claim := "not run"
	if in.Behavioral != nil {
		provenBy = in.Behavioral.ProvenBy
		claim = "UNPROVEN: the stub driver proves harness plumbing only, never real-agent reliability"
		switch provenBy {
		case "real-matrix":
			claim = "real agents ran every scenario, and a separate verifier read each final state"
		case "real-matrix-incomplete":
			claim = "UNPROVEN: a real-agent matrix started, and at least one trial could not be evaluated"
		}
	}
	report.Gates.Behavioral = BehavioralSummary{Severity: m.Severity("behavioral", "report-only"), Status: gateStatus(behavioralState, m.Severity("behavioral", "report-only")), ProvenBy: provenBy, Totals: map[string]int{}, Claim: claim}
	if in.Behavioral != nil {
		report.Gates.Behavioral.ScenarioCount = in.Behavioral.ScenarioCount
		report.Gates.Behavioral.Totals = in.Behavioral.Totals
		report.Gates.Behavioral.PassPowerK = in.Behavioral.PassPowerK
		report.Digests.Matrix = optional(in.Behavioral.MatrixDigest)
		report.Digests.Scenarios = optional(in.Behavioral.ScenarioDigest)
		report.Unproven = append(report.Unproven, prefixed("behavioral", in.Behavioral.Unproven)...)
	}

	report.Gates.Adversarial = AdversarialSummary{Severity: m.Severity("adversarial", "report-only"), Status: gateStatus(adversarialState, m.Severity("adversarial", "report-only"))}
	if in.Adversarial != nil {
		report.Gates.Adversarial.CaseCount = len(in.Adversarial.Cases)
		report.Gates.Adversarial.Digest = optional(in.Adversarial.ArtifactDigest)
		report.Digests.Adversarial = optional(in.Adversarial.ArtifactDigest)
	}

	anyFailed := checked.fatal != nil
	anyUnproven := false
	for _, state := range []gateState{staticState, conformanceState, behavioralState, adversarialState} {
		anyFailed = anyFailed || state.failed
		anyUnproven = anyUnproven || state.unproven
	}
	switch {
	case anyFailed:
		report.GateResult = verdict.Fail
	case anyUnproven:
		report.GateResult = verdict.Unproven
	default:
		report.GateResult = verdict.Pass
	}
	return report
}

func prefixed(gate string, reasons []string) []string {
	out := make([]string, len(reasons))
	for index, reason := range reasons {
		out[index] = gate + ": " + reason
	}
	return out
}

// ExitCode is 0 for pass, 1 for fail and 3 for unproven.
func ExitCode(report *Report) int { return report.GateResult.ExitCode() }

func markdownEscape(text string) string {
	text = strings.ReplaceAll(text, "|", `\|`)
	text = strings.ReplaceAll(text, "\r\n", " ")
	return strings.ReplaceAll(text, "\n", " ")
}

// Markdown renders the scorecard.
func Markdown(report *Report) string {
	gates := report.Gates
	lines := []string{
		"# right-ax scorecard",
		"",
		"- Generated: " + report.GeneratedAt,
		"- Gate result: **" + strings.ToUpper(string(report.GateResult)) + "**",
	}
	if report.Fatal != nil {
		lines = append(lines, fmt.Sprintf("- Fatal: **%s**: %s", report.Fatal.Code, report.Fatal.Message))
	}
	lines = append(lines,
		"",
		"right-ax gates and reports; it never signs off.",
		"",
		"## Gates",
		"",
		"| gate | severity | status | detail |",
		"|---|---|---|---|",
		fmt.Sprintf("| static | %s | %s | %d/%d rules failing, %d tools |", gates.Static.Severity, gates.Static.Status, gates.Static.FailCount, gates.Static.RuleCount, gates.Static.ToolCount),
		fmt.Sprintf("| conformance | %s | %s | %d of %d tools probed, %d CLI checks |", gates.Conformance.Severity, gates.Conformance.Status, gates.Conformance.ProbedCount, gates.Conformance.ToolCount, gates.Conformance.CLICheckCount),
		fmt.Sprintf("| behavioral | %s | %s | %s |", gates.Behavioral.Severity, gates.Behavioral.Status, markdownEscape(gates.Behavioral.Claim)),
		fmt.Sprintf("| adversarial | %s | %s | %d cases |", gates.Adversarial.Severity, gates.Adversarial.Status, gates.Adversarial.CaseCount),
		"",
	)
	if len(report.Unproven) > 0 {
		lines = append(lines, "## Unproven", "", "Nothing below failed. Each is something a gate could not establish, so the result is not a pass.", "")
		for _, reason := range report.Unproven {
			lines = append(lines, "- "+markdownEscape(reason))
		}
		lines = append(lines, "")
	}
	return strings.Join(lines, "\n")
}
