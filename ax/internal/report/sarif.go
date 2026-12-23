package report

import (
	"fmt"
	"sort"
	"strings"
)

// SARIF output. The invariant: `results` is empty exactly when no gate
// failed. Every failing static rule, conformance row or CLI check, behavioral
// scenario or trial, and adversarial case gets a result; a gate that failed
// in a way those mappings did not capture gets one generic result, so the
// document can never read clean while a gate did not.

type sarifText struct {
	Text string `json:"text"`
}

type sarifRule struct {
	ID               string    `json:"id"`
	ShortDescription sarifText `json:"shortDescription"`
}

type sarifLocation struct {
	PhysicalLocation struct {
		ArtifactLocation struct {
			URI string `json:"uri"`
		} `json:"artifactLocation"`
	} `json:"physicalLocation"`
}

type sarifResult struct {
	RuleID    string          `json:"ruleId"`
	Level     string          `json:"level"`
	Message   sarifText       `json:"message"`
	Locations []sarifLocation `json:"locations"`
}

type sarifDriver struct {
	Name           string      `json:"name"`
	InformationURI string      `json:"informationUri"`
	Rules          []sarifRule `json:"rules"`
}

type sarifRun struct {
	Tool struct {
		Driver sarifDriver `json:"driver"`
	} `json:"tool"`
	Results []sarifResult `json:"results"`
}

// Sarif is a SARIF 2.1.0 log.
type Sarif struct {
	Schema  string     `json:"$schema"`
	Version string     `json:"version"`
	Runs    []sarifRun `json:"runs"`
}

var sarifLevel = map[string]string{"error": "error", "warning": "warning", "info": "note"}

type sarifBuilder struct {
	rules   []sarifRule
	known   map[string]bool
	results []sarifResult
}

func (b *sarifBuilder) rule(id, claim string) {
	if !b.known[id] {
		b.known[id] = true
		b.rules = append(b.rules, sarifRule{ID: id, ShortDescription: sarifText{Text: claim}})
	}
}

func (b *sarifBuilder) push(id, claim, severity, evidence string) {
	b.rule(id, claim)
	level, ok := sarifLevel[severity]
	if !ok {
		level = "warning"
	}
	location := sarifLocation{}
	location.PhysicalLocation.ArtifactLocation.URI = "."
	b.results = append(b.results, sarifResult{RuleID: id, Level: level, Message: sarifText{Text: strings.TrimSpace(claim + ": " + evidence)}, Locations: []sarifLocation{location}})
}

func (b *sarifBuilder) has(prefix string) bool {
	for _, result := range b.results {
		if strings.HasPrefix(result.RuleID, prefix) {
			return true
		}
	}
	return false
}

// ToSarif renders the raw gate results as a SARIF log.
func ToSarif(in Inputs) *Sarif {
	b := &sarifBuilder{known: map[string]bool{}, rules: []sarifRule{}, results: []sarifResult{}}
	staticState, conformanceState, behavioralState, adversarialState := in.states()

	if in.Static != nil {
		for _, finding := range in.Static.Rules {
			b.rule(finding.RuleID, finding.Claim)
			if finding.Status == "fail" {
				b.push(finding.RuleID, finding.Claim, finding.Severity, finding.Evidence)
			}
		}
	}
	if staticState.failed && !b.has("static") {
		b.push("static-gate-failed", "static gate failed", "error", "static gate reported a failure not captured by per-rule mapping")
	}

	if in.Conformance != nil {
		if profile := in.Conformance.MCP; profile != nil {
			for _, row := range profile.Rows {
				if row.Status != "fail" && !anyNestedStatusFails(generic(row), 0) {
					continue
				}
				var parts []string
				for _, probe := range row.Probes {
					if probe.Status == "fail" {
						parts = append(parts, probe.Kind+": "+probe.Detail)
					}
				}
				names := make([]string, 0, len(row.Checks))
				for name := range row.Checks {
					names = append(names, name)
				}
				sort.Strings(names)
				for _, name := range names {
					if row.Checks[name].Status == "fail" {
						parts = append(parts, name+": "+row.Checks[name].Reason)
					}
				}
				evidence := "conformance row failed"
				if len(parts) > 0 {
					evidence = strings.Join(parts, "; ")
				}
				b.push("conformance-"+row.Tool, "conformance probe: "+row.Tool, "error", evidence)
			}
			for _, issue := range profile.ProtocolIssues {
				b.push("conformance-protocol", "MCP protocol conformance", "error", issue)
			}
		}
		if profile := in.Conformance.CLI; profile != nil {
			for _, check := range profile.Checks {
				if check.Status == "fail" {
					b.push("conformance-cli-"+check.ID, "CLI conformance: "+check.ID, "error", check.Detail)
				}
			}
		}
	}
	if conformanceState.failed && !b.has("conformance-") {
		b.push("conformance-gate-failed", "conformance gate failed", "error", "conformance gate reported a failure not captured by per-row mapping")
	}

	if in.Behavioral != nil {
		ids := make([]string, 0, len(in.Behavioral.ScenarioResults))
		for id := range in.Behavioral.ScenarioResults {
			ids = append(ids, id)
		}
		sort.Strings(ids)
		for _, id := range ids {
			if result := in.Behavioral.ScenarioResults[id]; result.Status == "fail" {
				b.push("behavioral-"+id, "behavioral scenario: "+id, "error", fmt.Sprintf("%d failing trial(s)", result.FailCount))
			}
		}
		for _, group := range in.Behavioral.Trials {
			for _, trial := range group.Trials {
				if trial.Status != "fail" {
					continue
				}
				evidence := "trial failed"
				if len(trial.Failures) > 0 {
					evidence = strings.Join(trial.Failures, "; ")
				}
				b.push(fmt.Sprintf("behavioral-%s-trial-%d", group.ScenarioID, trial.Trial), "behavioral trial: "+group.ScenarioID, "error", evidence)
			}
		}
	}
	if behavioralState.failed && !b.has("behavioral-") {
		b.push("behavioral-gate-failed", "behavioral gate failed", "error", "behavioral gate reported a failure not captured by per-scenario mapping")
	}

	if in.Adversarial != nil {
		for _, item := range in.Adversarial.Cases {
			if item.Status == "fail" {
				b.push("adversarial-"+item.CaseID, "adversarial case", "error", "the case did not produce its sealed outcome, or leaked")
			}
		}
	}
	if adversarialState.failed && !b.has("adversarial-") {
		b.push("adversarial-gate-failed", "adversarial gate failed", "error", "adversarial gate reported a failure")
	}

	if checked := checkIntegrity(staticState, conformanceState, behavioralState, adversarialState); checked.fatal != nil {
		id := "report-artifact-digest-mismatch"
		if checked.fatal.Code == "no_gates_executed" {
			id = "report-no-gates-executed"
		}
		b.push(id, checked.fatal.Code, "error", checked.fatal.Message)
	}

	run := sarifRun{Results: b.results}
	run.Tool.Driver = sarifDriver{Name: "right-ax", InformationURI: "https://github.com/bogusyogi/rightkit", Rules: b.rules}
	return &Sarif{
		Schema:  "https://raw.githubusercontent.com/oasis-tcs/sarif-spec/master/Schemata/sarif-schema-2.1.0.json",
		Version: "2.1.0",
		Runs:    []sarifRun{run},
	}
}
