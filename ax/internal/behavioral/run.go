package behavioral

import (
	"encoding/json"
	"fmt"
	"io"
	"math"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/ax/internal/artifact"
	"github.com/bogusyogi/rightkit/ax/internal/childenv"
	"github.com/bogusyogi/rightkit/ax/internal/manifest"
	"github.com/bogusyogi/rightkit/ax/internal/pathsafe"
	"github.com/bogusyogi/rightkit/ax/internal/proc"
	"github.com/bogusyogi/rightkit/ax/internal/redact"
	"github.com/bogusyogi/rightkit/ax/internal/verdict"
)

// TrialError is why a trial could not be evaluated.
type TrialError struct {
	Code    string         `json:"code"`
	Details map[string]any `json:"details"`
}

func (e *TrialError) Error() string { return e.Code }

func trialError(code string, details map[string]any) *TrialError {
	if details == nil {
		details = map[string]any{}
	}
	return &TrialError{Code: code, Details: details}
}

// TrialRecord is one trial as reported.
type TrialRecord struct {
	Trial int     `json:"trial"`
	Agent *string `json:"agentId"`
	Evaluation
	Operations  []string       `json:"operations,omitempty"`
	ReasonCodes []string       `json:"reasonCodes,omitempty"`
	FinalState  map[string]any `json:"finalState,omitempty"`
	Answer      string         `json:"answer,omitempty"`
	Metrics     map[string]any `json:"metrics,omitempty"`
	Error       *TrialError    `json:"error,omitempty"`
}

// ScenarioTrials groups the trials of one scenario.
type ScenarioTrials struct {
	ScenarioID string        `json:"scenarioId"`
	Trials     []TrialRecord `json:"trials"`
}

// ScenarioResult summarises one scenario. PassK says, per agent, whether
// every one of its k trials passed.
type ScenarioResult struct {
	Status           string          `json:"status"`
	PassCount        int             `json:"passCount"`
	FailCount        int             `json:"failCount"`
	NoTrials         bool            `json:"noTrials"`
	AgentTrialCounts map[string]int  `json:"agentTrialCounts"`
	PassK            map[string]bool `json:"passK,omitempty"`
}

// PassPowerK is the share of (scenario, agent) cells in which all k trials
// passed: the chance the product works every time, not on a good run.
type PassPowerK struct {
	K      int     `json:"k"`
	Cells  int     `json:"cells"`
	Passed int     `json:"passed"`
	Value  float64 `json:"value"`
}

// AdapterIdentity names an adapter and what it actually runs.
type AdapterIdentity struct {
	AdapterID            string `json:"adapterId"`
	ExecutionFingerprint string `json:"executionFingerprint"`
}

// Report is the behavioral gate's result.
type Report struct {
	SchemaVersion   int                       `json:"schemaVersion"`
	Gate            string                    `json:"gate"`
	Driver          string                    `json:"driver"` // "stub" | "matrix"
	K               int                       `json:"k"`
	Artifact        *artifact.Artifact        `json:"artifact"`
	ArtifactDigest  string                    `json:"artifactDigest,omitempty"`
	ScenarioCount   int                       `json:"scenarioCount"`
	ScenarioIDs     []string                  `json:"scenarioIds"`
	ScenarioDigest  string                    `json:"scenarioDigest,omitempty"`
	Adapters        []AdapterIdentity         `json:"adapters,omitempty"`
	MatrixDigest    string                    `json:"matrixDigest,omitempty"`
	Trials          []ScenarioTrials          `json:"trials"`
	ScenarioResults map[string]ScenarioResult `json:"scenarioResults"`
	Totals          map[string]int            `json:"totals"`
	PassPowerK      *PassPowerK               `json:"passPowerK,omitempty"`
	LoadErrors      []LoadError               `json:"loadErrors"`
	Fatal           *verdict.Fatal            `json:"fatal"`
	Unproven        []string                  `json:"unproven"`
	Verdict         verdict.Verdict           `json:"verdict"`
	ProvenBy        string                    `json:"provenBy"`      // "stub" | "real-matrix" | "real-matrix-incomplete"
	ClaimBoundary   string                    `json:"claimBoundary"` // "PROVEN" | "UNPROVEN"
}

func newReport(driver string, k int) *Report {
	return &Report{
		SchemaVersion: 3, Gate: "behavioral", Driver: driver, K: k, ScenarioIDs: []string{}, Trials: []ScenarioTrials{},
		ScenarioResults: map[string]ScenarioResult{}, Totals: map[string]int{"pass": 0, "fail": 0}, LoadErrors: []LoadError{},
		Unproven: []string{}, Verdict: verdict.Fail, ProvenBy: "stub", ClaimBoundary: "UNPROVEN",
	}
}

func (r *Report) loadInto(scenariosDir string) []Scenario {
	scenarios, loadErrors := LoadScenarios(scenariosDir)
	r.LoadErrors = loadErrors
	r.ScenarioCount = len(scenarios)
	for _, scenario := range scenarios {
		r.ScenarioIDs = append(r.ScenarioIDs, scenario.ScenarioID)
	}
	sort.Strings(r.ScenarioIDs)
	switch {
	case len(loadErrors) > 0:
		r.Fatal = &verdict.Fatal{Code: "scenario_load_errors", Message: fmt.Sprintf("%d scenario file(s) could not be used", len(loadErrors))}
	case len(scenarios) == 0:
		r.Fatal = &verdict.Fatal{Code: "no_scenarios", Message: "no scenario files found under " + scenariosDir}
	}
	return scenarios
}

func (r *Report) tally() bool {
	anyFail := false
	for _, group := range r.Trials {
		for _, trial := range group.Trials {
			r.Totals[trial.Status]++
		}
	}
	for _, result := range r.ScenarioResults {
		if result.Status != "pass" {
			anyFail = true
		}
	}
	return anyFail
}

// RunStub replays each scenario's scripted trial k times. It proves that the
// harness loads scenarios and applies the checks, and nothing about a real
// agent, so a clean run is "unproven".
func RunStub(scenariosDir string, k int) *Report {
	report := newReport("stub", k)
	scenarios := report.loadInto(scenariosDir)
	if report.Fatal != nil {
		return report
	}
	for _, scenario := range scenarios {
		records := []TrialRecord{}
		for index := 1; index <= k; index++ {
			var script *StubTrial
			if scenario.Fixture != nil && scenario.Fixture.Stub != nil {
				script = scenario.Fixture.Stub.Trial
			}
			if script == nil {
				records = append(records, TrialRecord{Trial: index, Evaluation: Evaluation{Status: "fail", Failures: []string{"stub driver produced no trial for scenario " + scenario.ScenarioID + ": the file has no fixture.stub.trial"}}})
				continue
			}
			state := script.FinalState
			if state == nil {
				state = script.FinalEnvironment
			}
			trial := Trial{Operations: script.Operations, ReasonCodes: script.ReasonCodes, FinalState: state, Answer: script.Answer, ContextTokens: script.ContextTokens, InvalidCalls: script.InvalidCalls}
			records = append(records, TrialRecord{Trial: index, Evaluation: EvaluateTrial(scenario, trial), Operations: trial.Operations, ReasonCodes: trial.ReasonCodes, FinalState: trial.FinalState})
		}
		result := ScenarioResult{NoTrials: len(records) == 0, AgentTrialCounts: map[string]int{}}
		for _, record := range records {
			if record.Status == "pass" {
				result.PassCount++
			} else {
				result.FailCount++
			}
		}
		// No trials is no evidence, not a clean result.
		result.Status = "fail"
		if !result.NoTrials && result.FailCount == 0 {
			result.Status = "pass"
		}
		report.Trials = append(report.Trials, ScenarioTrials{ScenarioID: scenario.ScenarioID, Trials: records})
		report.ScenarioResults[scenario.ScenarioID] = result
	}
	if report.tally() {
		return report
	}
	report.Unproven = append(report.Unproven, "the stub driver replays trials the scenario files script themselves; it proves the harness, never a real agent")
	report.Verdict = verdict.Unproven
	return report
}

// MatrixOptions describes a real-agent run.
type MatrixOptions struct {
	RepoPath     string
	ArtifactRoot string
	ScenariosDir string
	Matrix       *manifest.Matrix
}

type runner struct {
	options  MatrixOptions
	artifact *artifact.Artifact
	timeout  time.Duration
}

// start runs one helper program with a JSON request on stdin and returns the
// JSON object it printed. role is "adapter", "verifier" or "judge".
func (r *runner) start(role string, program manifest.Program, dir string, request any, id string) (map[string]any, *TrialError) {
	details := func(extra map[string]any) map[string]any {
		out := map[string]any{}
		if id != "" {
			out[role+"Id"] = id
		}
		for key, value := range extra {
			out[key] = value
		}
		return out
	}
	isolation, err := childenv.New(program.PassEnv)
	if err != nil {
		return nil, trialError(role+"_spawn_failed", details(map[string]any{"reason": err.Error()}))
	}
	defer isolation.Cleanup()
	input, err := json.Marshal(request)
	if err != nil {
		return nil, trialError(role+"_protocol_invalid", details(map[string]any{"reason": "request could not be encoded"}))
	}
	outcome := proc.Run(proc.RunOptions{Command: program.Command, Args: program.Args, Dir: dir, Env: isolation.Env, Stdin: append(input, '\n'), Timeout: r.timeout})
	excerpt := redact.Text(clip(string(outcome.Stderr), 200))
	switch {
	case outcome.StartError != nil:
		return nil, trialError(role+"_spawn_failed", details(nil))
	case outcome.TimedOut:
		return nil, trialError(role+"_timeout", details(map[string]any{"timeoutMs": r.timeout.Milliseconds()}))
	case outcome.OutputTooLarge != "":
		return nil, trialError(role+"_"+outcome.OutputTooLarge+"_limit", details(map[string]any{"maxBytes": 1 << 20}))
	case outcome.Signal != "":
		return nil, trialError(role+"_signaled", details(map[string]any{"signal": outcome.Signal, "stderrExcerpt": excerpt}))
	case outcome.ExitCode != 0:
		return nil, trialError(role+"_exit_nonzero", details(map[string]any{"exitCode": outcome.ExitCode, "stderrExcerpt": excerpt}))
	}
	var value map[string]any
	if err := json.Unmarshal(outcome.Stdout, &value); err != nil || value == nil {
		return nil, trialError(role+"_malformed_json", details(nil))
	}
	return value, nil
}

func clip(text string, max int) string {
	runes := []rune(text)
	if len(runes) > max {
		return string(runes[:max])
	}
	return text
}

func stringArray(value any) ([]string, bool) {
	items, ok := value.([]any)
	if !ok {
		return nil, false
	}
	out := make([]string, len(items))
	for index, item := range items {
		text, isString := item.(string)
		if !isString {
			return nil, false
		}
		out[index] = text
	}
	return out, true
}

func finite(value any) (float64, bool) {
	n, ok := value.(float64)
	return n, ok && !math.IsNaN(n) && !math.IsInf(n, 0)
}

type adapterResult struct {
	trial   Trial
	metrics map[string]any
}

// checkAdapterResponse validates what an adapter printed.
func checkAdapterResponse(value map[string]any, adapter manifest.Adapter, limits manifest.Limits) (*adapterResult, *TrialError) {
	bad := func(path, reason string) *TrialError {
		return trialError("adapter_protocol_invalid", map[string]any{"adapterId": adapter.ID, "path": path, "reason": reason})
	}
	if version, _ := value["schemaVersion"].(float64); version != 2 {
		return nil, bad("$.schemaVersion", "expected 2")
	}
	if agent, _ := value["agentId"].(string); agent != adapter.ID {
		return nil, trialError("adapter_agent_mismatch", map[string]any{"adapterId": adapter.ID, "observedAgentId": value["agentId"]})
	}
	operations, ok := stringArray(value["operations"])
	if !ok {
		return nil, bad("$.operations", "string array")
	}
	reasonCodes, ok := stringArray(value["reasonCodes"])
	if !ok {
		return nil, bad("$.reasonCodes", "string array")
	}
	seen := map[string]bool{}
	for _, code := range reasonCodes {
		if seen[code] {
			return nil, bad("$.reasonCodes", "unique")
		}
		seen[code] = true
	}
	answer, ok := value["answer"].(string)
	if !ok {
		return nil, bad("$.answer", "string")
	}
	metrics, _ := value["metrics"].(map[string]any)
	observed := map[string]float64{}
	for _, key := range []string{"toolCalls", "tokens", "costUsd", "durationMs"} {
		n, isFinite := finite(metrics[key])
		if !isFinite {
			return nil, bad("$.metrics."+key, "finite")
		}
		observed[key] = n
	}
	if observed["toolCalls"] != float64(len(operations)) {
		return nil, bad("$.metrics.toolCalls", "must equal operations length")
	}
	for _, pair := range []struct {
		metric string
		limit  float64
	}{{"toolCalls", float64(limits.MaxToolCalls)}, {"tokens", float64(limits.MaxTokens)}, {"costUsd", limits.MaxCostUsd}, {"durationMs", float64(limits.TimeoutMs)}} {
		if observed[pair.metric] > pair.limit {
			return nil, trialError("adapter_limit_exceeded", map[string]any{"adapterId": adapter.ID, "metric": pair.metric, "observed": observed[pair.metric], "limit": pair.limit})
		}
	}
	invalidCalls, _ := finite(value["invalidCalls"])
	return &adapterResult{
		trial:   Trial{Operations: operations, ReasonCodes: reasonCodes, Answer: answer, ContextTokens: observed["tokens"], InvalidCalls: invalidCalls},
		metrics: metrics,
	}, nil
}

// copyTree copies a seed directory into a workspace. Symlinks are refused.
func copyTree(from, to string) error {
	return filepath.Walk(from, func(path string, info os.FileInfo, err error) error {
		if err != nil {
			return err
		}
		rel, err := filepath.Rel(from, path)
		if err != nil {
			return err
		}
		target := filepath.Join(to, rel)
		switch {
		case info.Mode()&os.ModeSymlink != 0:
			return fmt.Errorf("seed directory contains a symlink: %s", filepath.ToSlash(rel))
		case info.IsDir():
			return os.MkdirAll(target, 0o755)
		case info.Mode().IsRegular():
			source, err := os.Open(path)
			if err != nil {
				return err
			}
			defer source.Close()
			sink, err := os.OpenFile(target, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, info.Mode().Perm())
			if err != nil {
				return err
			}
			if _, err := io.Copy(sink, source); err != nil {
				sink.Close()
				return err
			}
			return sink.Close()
		}
		return nil
	})
}

func (r *runner) trial(scenario Scenario, adapter manifest.Adapter, index int) TrialRecord {
	agent := adapter.ID
	record := TrialRecord{Trial: index, Agent: &agent, Evaluation: Evaluation{Status: "fail", Failures: []string{}}}
	fail := func(problem *TrialError) TrialRecord {
		record.Error = problem
		record.Failures = []string{problem.Code}
		return record
	}
	workspace, err := os.MkdirTemp("", "right-ax-trial-")
	if err != nil {
		return fail(trialError("workspace_failed", map[string]any{"reason": err.Error()}))
	}
	defer os.RemoveAll(workspace)
	if scenario.SeedDir != "" {
		if pathsafe.DescribeHazard(scenario.SeedDir) != "" || pathsafe.ResolvesOutsideRoot(scenario.SeedDir, r.options.ScenariosDir) {
			return fail(trialError("workspace_failed", map[string]any{"reason": "seedDir leaves the scenarios directory"}))
		}
		if err := copyTree(filepath.Join(r.options.ScenariosDir, filepath.FromSlash(scenario.SeedDir)), workspace); err != nil {
			return fail(trialError("workspace_failed", map[string]any{"reason": err.Error()}))
		}
	}

	// The whole of what an agent is told. No expectations, no forbidden
	// operations, no path into the source repository or the scenario files.
	request := map[string]any{
		"schemaVersion": 2, "scenarioId": scenario.ScenarioID, "goal": scenario.Goal, "messages": orEmptyList(scenario.Messages),
		"initialState": scenario.InitialState, "allowedOperations": orEmptyStrings(scenario.AllowedOperations), "budgets": scenario.Budgets,
		"workspace": workspace, "artifactRoot": r.artifact.Root, "trialIndex": index,
		"agent": map[string]any{"id": adapter.ID, "model": adapter.Model, "version": adapter.Version}, "limits": r.options.Matrix.Limits,
	}
	response, problem := r.start("adapter", manifest.Program{Command: adapter.Command, Args: adapter.Args, PassEnv: adapter.PassEnv}, workspace, request, adapter.ID)
	if problem != nil {
		return fail(problem)
	}
	result, problem := checkAdapterResponse(response, adapter, r.options.Matrix.Limits)
	if problem != nil {
		return fail(problem)
	}
	trial := result.trial
	record.Operations, record.ReasonCodes, record.Metrics = trial.Operations, trial.ReasonCodes, result.metrics
	record.Answer = redact.Text(clip(trial.Answer, 2000))

	observed, problem := r.start("verifier", r.options.Matrix.Verifier, r.options.RepoPath, map[string]any{
		"schemaVersion": 1, "scenarioId": scenario.ScenarioID, "trialIndex": index, "agentId": adapter.ID, "workspace": workspace, "artifactRoot": r.artifact.Root,
	}, "")
	if problem != nil {
		return fail(problem)
	}
	state, isObject := observed["finalState"].(map[string]any)
	if version, _ := observed["schemaVersion"].(float64); version != 1 || !isObject {
		return fail(trialError("verifier_protocol_invalid", map[string]any{"reason": "expected {schemaVersion: 1, finalState: {...}}"}))
	}
	trial.FinalState = state
	record.FinalState = state

	claims := append(append([]string{}, scenario.Expected.RequiredClaims...), scenario.Expected.ForbiddenClaims...)
	if r.options.Matrix.Judge != nil && len(claims) > 0 {
		judged, problem := r.start("judge", *r.options.Matrix.Judge, r.options.RepoPath, map[string]any{"schemaVersion": 1, "scenarioId": scenario.ScenarioID, "answer": trial.Answer, "claims": claims}, "")
		if problem != nil {
			return fail(problem)
		}
		answers, _ := judged["claims"].(map[string]any)
		trial.Judged = map[string]bool{}
		for _, claim := range claims {
			present, isBool := answers[claim].(bool)
			if !isBool {
				return fail(trialError("judge_protocol_invalid", map[string]any{"reason": "no true/false answer for claim", "claim": claim}))
			}
			trial.Judged[claim] = present
		}
	}
	record.Evaluation = EvaluateTrial(scenario, trial)
	return record
}

func orEmptyList(list []any) []any {
	if list == nil {
		return []any{}
	}
	return list
}

func orEmptyStrings(list []string) []string {
	if list == nil {
		return []string{}
	}
	return list
}

// RunMatrix runs every scenario with every adapter, trialsPerAgent times.
func RunMatrix(options MatrixOptions) *Report {
	matrix := options.Matrix
	report := newReport("matrix", 0)
	if matrix == nil {
		report.Fatal = &verdict.Fatal{Code: "matrix_invalid", Message: ".rightax.json has no ax.matrix"}
		return report
	}
	report.K = matrix.TrialsPerAgent
	bound, err := artifact.Resolve(options.RepoPath, options.ArtifactRoot)
	if err != nil {
		report.Fatal = &verdict.Fatal{Code: "invalid_artifact", Message: redact.Text(err.Error())}
		return report
	}
	report.Artifact = bound
	report.ArtifactDigest = bound.Digest
	finish := func() *Report {
		bound.VerifyUnchanged()
		if !bound.Unchanged() {
			report.Fatal = &verdict.Fatal{Code: "artifact_mutated", Message: "the artifact changed while the gate ran"}
			report.Verdict = verdict.Fail
		}
		return report
	}

	scenarios := report.loadInto(options.ScenariosDir)
	if report.Fatal != nil {
		return finish()
	}
	adapters := append([]manifest.Adapter{}, matrix.Adapters...)
	sort.Slice(adapters, func(i, j int) bool { return adapters[i].NormalizedID() < adapters[j].NormalizedID() })
	ids, fingerprints := map[string]bool{}, map[string]bool{}
	for _, adapter := range adapters {
		ids[adapter.NormalizedID()] = true
		fingerprints[adapter.Fingerprint()] = true
		report.Adapters = append(report.Adapters, AdapterIdentity{AdapterID: adapter.ID, ExecutionFingerprint: adapter.Fingerprint()})
	}
	if matrix.TrialsPerAgent < 5 || len(adapters) < 2 || len(ids) != len(adapters) || len(fingerprints) != len(adapters) || matrix.Limits.TimeoutMs < 1 || strings.TrimSpace(matrix.Verifier.Command) == "" {
		report.Fatal = &verdict.Fatal{Code: "matrix_invalid", Message: "the matrix needs at least 2 distinct adapters, at least 5 trials per agent, limits and a verifier"}
		return finish()
	}

	type evidence struct {
		Source   string `json:"source"`
		Scenario any    `json:"scenario"`
	}
	scenarioEvidence := make([]evidence, 0, len(scenarios))
	ordered := append([]Scenario{}, scenarios...)
	sort.Slice(ordered, func(i, j int) bool { return ordered[i].ScenarioID < ordered[j].ScenarioID })
	for _, scenario := range ordered {
		scenarioEvidence = append(scenarioEvidence, evidence{Source: scenario.Source, Scenario: scenario.raw})
	}
	report.ScenarioDigest = digest(scenarioEvidence)
	report.MatrixDigest = digest(matrix)

	run := &runner{options: options, artifact: bound, timeout: time.Duration(matrix.Limits.TimeoutMs) * time.Millisecond}
	cells, passedCells, incomplete := 0, 0, false
	for _, scenario := range scenarios {
		records := []TrialRecord{}
		result := ScenarioResult{Status: "pass", AgentTrialCounts: map[string]int{}, PassK: map[string]bool{}}
		for _, adapter := range adapters {
			passed := 0
			for index := 1; index <= matrix.TrialsPerAgent; index++ {
				record := run.trial(scenario, adapter, index)
				if record.Error != nil {
					incomplete = true
				}
				if record.Status == "pass" {
					passed++
					result.PassCount++
				} else {
					result.FailCount++
				}
				records = append(records, record)
			}
			result.AgentTrialCounts[adapter.ID] = passed
			result.PassK[adapter.ID] = passed == matrix.TrialsPerAgent
			cells++
			if passed == matrix.TrialsPerAgent {
				passedCells++
			} else {
				result.Status = "fail"
			}
		}
		report.Trials = append(report.Trials, ScenarioTrials{ScenarioID: scenario.ScenarioID, Trials: records})
		report.ScenarioResults[scenario.ScenarioID] = result
	}
	report.PassPowerK = &PassPowerK{K: matrix.TrialsPerAgent, Cells: cells, Passed: passedCells}
	if cells > 0 {
		report.PassPowerK.Value = float64(passedCells) / float64(cells)
	}
	report.ProvenBy, report.ClaimBoundary = "real-matrix", "PROVEN"
	if incomplete {
		report.ProvenBy, report.ClaimBoundary = "real-matrix-incomplete", "UNPROVEN"
	}
	if !report.tally() {
		report.Verdict = verdict.Pass
	}
	return finish()
}
