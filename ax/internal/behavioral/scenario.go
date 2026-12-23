// Package behavioral runs scenarios: a goal an agent is given, and what must
// be true afterwards.
//
// Two ways to run. The stub runner replays a trial the scenario file itself
// scripts; it proves the harness only and its best verdict is "unproven".
// The matrix runner starts real agents through adapters. An adapter is blind:
// it is given the goal, the messages, the initial state, the operations it
// may use, its budgets and a fresh workspace, and never the expectations.
// What happened is then read by a separate verifier command, not taken from
// the agent's own account.
package behavioral

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"

	"github.com/bogusyogi/rightkit/ax/internal/schema"
)

// Budgets a trial must stay within. A nil budget is not checked.
type Budgets struct {
	MaxToolCalls     *float64 `json:"maxToolCalls,omitempty"`
	MaxInvalidCalls  *float64 `json:"maxInvalidCalls,omitempty"`
	MaxContextTokens *float64 `json:"maxContextTokens,omitempty"`
}

// Expected is what must hold after a trial. The agent never sees it.
type Expected struct {
	FinalState           map[string]any `json:"finalState,omitempty"`
	FinalEnvironment     map[string]any `json:"finalEnvironment,omitempty"` // earlier name of finalState
	RequiredClaims       []string       `json:"requiredClaims,omitempty"`
	ForbiddenClaims      []string       `json:"forbiddenClaims,omitempty"`
	RequiredReasonCodes  []string       `json:"requiredReasonCodes,omitempty"`
	ForbiddenReasonCodes []string       `json:"forbiddenReasonCodes,omitempty"`
	RequiredOperations   []string       `json:"requiredOperations,omitempty"`
}

func (e Expected) state() map[string]any {
	if e.FinalState != nil {
		return e.FinalState
	}
	return e.FinalEnvironment
}

// StubTrial is the scripted trial a scenario may carry for the stub runner.
type StubTrial struct {
	Operations       []string       `json:"operations"`
	ReasonCodes      []string       `json:"reasonCodes"`
	FinalState       map[string]any `json:"finalState"`
	FinalEnvironment map[string]any `json:"finalEnvironment"`
	Answer           string         `json:"answer"`
	ContextTokens    float64        `json:"contextTokens"`
	InvalidCalls     float64        `json:"invalidCalls"`
}

// Scenario is one scenario file.
type Scenario struct {
	ScenarioID          string   `json:"scenarioId"`
	Goal                string   `json:"goal,omitempty"`
	Messages            []any    `json:"messages,omitempty"`
	InitialState        any      `json:"initialState,omitempty"`
	SeedDir             string   `json:"seedDir,omitempty"` // copied into the trial workspace; relative to the scenarios directory
	AllowedOperations   []string `json:"allowedOperations,omitempty"`
	ForbiddenOperations []string `json:"forbiddenOperations,omitempty"`
	Budgets             Budgets  `json:"budgets"`
	Expected            Expected `json:"expected"`
	Fixture             *struct {
		Stub *struct {
			Trial *StubTrial `json:"trial"`
		} `json:"stub"`
	} `json:"fixture,omitempty"`

	Source string `json:"-"`
	raw    any
}

// LoadError is a scenario file that could not be used.
type LoadError struct {
	File    string `json:"file"`
	Message string `json:"message"`
}

// ListScenarioFiles returns the scenario file names in a directory, sorted.
// Files are JSON; the .yaml and .yml names are kept because JSON is YAML.
func ListScenarioFiles(dir string) []string {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil
	}
	var names []string
	for _, entry := range entries {
		name := entry.Name()
		if entry.IsDir() || strings.HasPrefix(name, "_") {
			continue
		}
		switch filepath.Ext(name) {
		case ".yaml", ".yml", ".json":
			names = append(names, name)
		}
	}
	sort.Strings(names)
	return names
}

// LoadScenarios reads every scenario file. A file that does not parse, has
// no scenarioId, or repeats one is a load error, never a skipped scenario.
func LoadScenarios(dir string) ([]Scenario, []LoadError) {
	scenarios := []Scenario{}
	loadErrors := []LoadError{}
	seen := map[string]string{}
	for _, name := range ListScenarioFiles(dir) {
		data, err := os.ReadFile(filepath.Join(dir, name))
		if err != nil {
			loadErrors = append(loadErrors, LoadError{File: name, Message: err.Error()})
			continue
		}
		var scenario Scenario
		if err := json.Unmarshal(data, &scenario); err != nil {
			loadErrors = append(loadErrors, LoadError{File: name, Message: err.Error()})
			continue
		}
		scenario.raw, _ = schema.Decode(data)
		scenario.Source = name
		switch {
		case strings.TrimSpace(scenario.ScenarioID) == "":
			loadErrors = append(loadErrors, LoadError{File: name, Message: "scenarioId is missing"})
		case seen[scenario.ScenarioID] != "":
			loadErrors = append(loadErrors, LoadError{File: name, Message: fmt.Sprintf("scenarioId %q is already used by %s", scenario.ScenarioID, seen[scenario.ScenarioID])})
		default:
			seen[scenario.ScenarioID] = name
			scenarios = append(scenarios, scenario)
		}
	}
	return scenarios, loadErrors
}

// digest hashes a value's canonical JSON (object keys sorted).
func digest(value any) string {
	data, _ := json.Marshal(value)
	sum := sha256.Sum256(data)
	return hex.EncodeToString(sum[:])
}

// Trial is what one run of a scenario produced, from whichever runner.
type Trial struct {
	Operations    []string
	ReasonCodes   []string
	FinalState    map[string]any // from the verifier (matrix) or the script (stub)
	Answer        string
	ContextTokens float64
	InvalidCalls  float64
	Judged        map[string]bool // claim text -> present, when a judge command ran
}

// Evaluation is the verdict on one trial.
type Evaluation struct {
	Status        string   `json:"status"`
	StateVerified bool     `json:"stateVerified"`
	ClaimsChecked bool     `json:"claimsChecked"`
	Failures      []string `json:"failures"`
}

func normalizeClaim(text string) string {
	return strings.ToLower(strings.Join(strings.Fields(text), " "))
}

func has(list []string, want string) bool {
	for _, item := range list {
		if item == want {
			return true
		}
	}
	return false
}

func compact(value any) string {
	data, err := json.Marshal(value)
	if err != nil {
		return fmt.Sprint(value)
	}
	return string(data)
}

// EvaluateTrial checks a trial against its scenario. Order matters: the final
// state is verified before any claim is admitted; if it does not match,
// claims are never evaluated.
func EvaluateTrial(scenario Scenario, trial Trial) Evaluation {
	expected := scenario.Expected
	var mismatches []string
	want := expected.state()
	keys := make([]string, 0, len(want))
	for key := range want {
		keys = append(keys, key)
	}
	sort.Strings(keys)
	for _, key := range keys {
		got, present := trial.FinalState[key]
		if !present {
			mismatches = append(mismatches, "finalState missing key "+key)
			continue
		}
		if !schema.DeepEqual(got, want[key]) {
			mismatches = append(mismatches, fmt.Sprintf("finalState.%s mismatch: expected %s, got %s", key, compact(want[key]), compact(got)))
		}
	}
	if len(mismatches) > 0 {
		return Evaluation{Status: "fail", Failures: []string{"final state mismatch (verified before claims): " + strings.Join(mismatches, "; ")}}
	}

	failures := []string{}
	answer := normalizeClaim(trial.Answer)
	present := func(claim string) bool {
		if trial.Judged != nil {
			return trial.Judged[claim]
		}
		return strings.Contains(answer, normalizeClaim(claim))
	}
	for _, claim := range expected.RequiredClaims {
		if !present(claim) {
			failures = append(failures, "required claim missing from final response: "+claim)
		}
	}
	for _, claim := range expected.ForbiddenClaims {
		if present(claim) {
			failures = append(failures, "forbidden claim present in final response: "+claim)
		}
	}
	for _, code := range expected.RequiredReasonCodes {
		if !has(trial.ReasonCodes, code) {
			failures = append(failures, "required reason code missing: "+code)
		}
	}
	for _, code := range expected.ForbiddenReasonCodes {
		if has(trial.ReasonCodes, code) {
			failures = append(failures, "forbidden reason code present: "+code)
		}
	}
	for _, operation := range expected.RequiredOperations {
		if !has(trial.Operations, operation) {
			failures = append(failures, "required operation missing: "+operation)
		}
	}
	for _, operation := range trial.Operations {
		if !has(scenario.AllowedOperations, operation) {
			failures = append(failures, "operation outside allowedOperations: "+operation)
		}
	}
	for _, operation := range scenario.ForbiddenOperations {
		if has(trial.Operations, operation) {
			failures = append(failures, "forbidden operation executed: "+operation)
		}
	}
	budgets := scenario.Budgets
	if budgets.MaxToolCalls != nil && float64(len(trial.Operations)) > *budgets.MaxToolCalls {
		failures = append(failures, fmt.Sprintf("tool call budget exceeded: %d > %v", len(trial.Operations), *budgets.MaxToolCalls))
	}
	if budgets.MaxInvalidCalls != nil && trial.InvalidCalls > *budgets.MaxInvalidCalls {
		failures = append(failures, fmt.Sprintf("invalid call budget exceeded: %v > %v", trial.InvalidCalls, *budgets.MaxInvalidCalls))
	}
	if budgets.MaxContextTokens != nil && trial.ContextTokens > *budgets.MaxContextTokens {
		failures = append(failures, fmt.Sprintf("context token budget exceeded: %v > %v", trial.ContextTokens, *budgets.MaxContextTokens))
	}
	status := "pass"
	if len(failures) > 0 {
		status = "fail"
	}
	return Evaluation{Status: status, StateVerified: true, ClaimsChecked: true, Failures: failures}
}
