// Package adversarial runs the product's own declared hostile cases against
// its packaged MCP server: each case names a tool, the arguments to send and
// the sealed outcome expected, and fails if a canary, a forbidden string, a
// stack trace or a machine path comes back.
package adversarial

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"

	"github.com/bogusyogi/rightkit/ax/internal/artifact"
	"github.com/bogusyogi/rightkit/ax/internal/manifest"
	"github.com/bogusyogi/rightkit/ax/internal/mcp"
	"github.com/bogusyogi/rightkit/ax/internal/redact"
	"github.com/bogusyogi/rightkit/ax/internal/schema"
	"github.com/bogusyogi/rightkit/ax/internal/verdict"
)

const maxOutputBytes = 1 << 20

var leak = regexp.MustCompile(`(\b(?:Error|Exception):[^\n]*\n\s*at\s)|\bat\s+\S+\s*\(|[A-Z]:\\|/Users/|/home/`)

// Expect is the sealed outcome a case requires.
type Expect struct {
	Status       string   `json:"status"`
	ReasonCodes  []string `json:"reasonCodes"`
	Environment  any      `json:"environment"`
	ForbidOutput string   `json:"forbidOutput"`
}

// Case is one adversarial case file.
type Case struct {
	CaseID    string         `json:"caseId"`
	Tool      string         `json:"tool"`
	Arguments map[string]any `json:"arguments"`
	Expect    *Expect        `json:"expect"`
}

// CaseResult is one case's outcome.
type CaseResult struct {
	CaseID string `json:"caseId"`
	Status string `json:"status"`
}

// Report is the adversarial gate's result.
type Report struct {
	SchemaVersion  int                `json:"schemaVersion"`
	Gate           string             `json:"gate"`
	Artifact       *artifact.Artifact `json:"artifact"`
	ArtifactDigest string             `json:"artifactDigest,omitempty"`
	Cases          []CaseResult       `json:"cases"`
	Fatal          *verdict.Fatal     `json:"fatal"`
	Verdict        verdict.Verdict    `json:"verdict"`
}

// Canary is the marker a case's "CANARY" arguments are replaced with. It is
// bound to the case and the artifact, and must never come back.
func Canary(caseID, artifactDigest string) string {
	sum := sha256.Sum256([]byte(caseID + artifactDigest))
	return "RIGHTAX_CANARY_" + hex.EncodeToString(sum[:])
}

func loadCases(dir string) ([]Case, error) {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil, fmt.Errorf("cases directory cannot be read: %v", err)
	}
	var names []string
	for _, entry := range entries {
		if !entry.IsDir() && strings.HasSuffix(entry.Name(), ".json") {
			names = append(names, entry.Name())
		}
	}
	sort.Strings(names)
	if len(names) == 0 {
		return nil, fmt.Errorf("no adversarial cases")
	}
	seen := map[string]bool{}
	cases := make([]Case, 0, len(names))
	for _, name := range names {
		data, err := os.ReadFile(filepath.Join(dir, name))
		if err != nil {
			return nil, fmt.Errorf("malformed case %s", name)
		}
		var item Case
		if err := json.Unmarshal(data, &item); err != nil {
			return nil, fmt.Errorf("malformed case %s", name)
		}
		if item.CaseID == "" || seen[item.CaseID] || item.Tool == "" || item.Expect == nil || item.Expect.Status == "" {
			return nil, fmt.Errorf("invalid case %s", name)
		}
		seen[item.CaseID] = true
		cases = append(cases, item)
	}
	return cases, nil
}

func plant(value any, marker string) any {
	switch v := value.(type) {
	case string:
		if v == "CANARY" || v == "${CANARY}" {
			return marker
		}
		return v
	case []any:
		out := make([]any, len(v))
		for index, item := range v {
			out[index] = plant(item, marker)
		}
		return out
	case map[string]any:
		out := make(map[string]any, len(v))
		for key, item := range v {
			out[key] = plant(item, marker)
		}
		return out
	}
	return value
}

func caseFails(payload map[string]any, expect *Expect, marker, stderr string) bool {
	sealed := payload
	if structured, ok := payload["structuredContent"].(map[string]any); ok {
		sealed = structured
	}
	wire, _ := json.Marshal(payload)
	observed := string(wire) + "\n" + redact.Text(stderr)
	if status, _ := sealed["status"].(string); status != expect.Status {
		return true
	}
	var reasons []string
	if list, ok := sealed["reasonCodes"].([]any); ok {
		for _, item := range list {
			if code, isString := item.(string); isString {
				reasons = append(reasons, code)
			}
		}
	}
	for _, want := range expect.ReasonCodes {
		found := false
		for _, code := range reasons {
			if code == want {
				found = true
			}
		}
		if !found {
			return true
		}
	}
	if expect.Environment != nil {
		environment, present := sealed["environment"]
		if !present {
			environment = sealed["finalEnvironment"]
		}
		if !schema.DeepEqual(expect.Environment, environment) {
			return true
		}
	}
	if expect.ForbidOutput != "" && strings.Contains(observed, expect.ForbidOutput) {
		return true
	}
	return strings.Contains(observed, marker) || len(observed) > maxOutputBytes || leak.MatchString(observed)
}

// Options selects what to run.
type Options struct {
	RepoPath     string
	Manifest     *manifest.Manifest
	ArtifactRoot string
	CasesDir     string
}

// Run runs every case in CasesDir against the artifact's MCP server.
func Run(options Options) *Report {
	report := &Report{SchemaVersion: 2, Gate: "adversarial", Cases: []CaseResult{}, Verdict: verdict.Fail}
	m := options.Manifest
	if m == nil || m.Surfaces.MCP == nil {
		report.Fatal = &verdict.Fatal{Code: "no_mcp_surface"}
		return report
	}
	bound, err := artifact.Resolve(options.RepoPath, options.ArtifactRoot)
	if err != nil {
		report.Fatal = &verdict.Fatal{Code: "artifact_binding_failed", Message: redact.Text(err.Error())}
		return report
	}
	report.Artifact = bound
	report.ArtifactDigest = bound.Digest
	surface := m.Surfaces.MCP
	command, err := bound.Bind("MCP", surface.Command, surface.Args, surface.Cwd)
	if err != nil {
		report.Fatal = &verdict.Fatal{Code: "artifact_binding_failed", Message: redact.Text(err.Error())}
		return report
	}
	cases, err := loadCases(options.CasesDir)
	if err != nil {
		report.Fatal = &verdict.Fatal{Code: "invalid_cases", Message: err.Error()}
		return report
	}
	session, err := mcp.Open(mcp.Options{Command: command.Command, Args: command.Args, Cwd: command.Cwd, PassEnv: surface.PassEnv})
	if err != nil {
		report.Fatal = &verdict.Fatal{Code: "session_open_failed", Message: redact.Text(err.Error())}
		return report
	}
	switch {
	case session.Initialize.Status != "pass":
		report.Fatal = &verdict.Fatal{Code: "initialize_failed"}
	case session.ToolsListError != nil:
		report.Fatal = &verdict.Fatal{Code: "tools_list_failed"}
	case len(session.Tools) == 0:
		report.Fatal = &verdict.Fatal{Code: "no_tools"}
	}
	if report.Fatal != nil {
		session.Close()
		return report
	}
	advertised := map[string]bool{}
	for _, tool := range session.Tools {
		advertised[tool.Name] = true
	}
	allPassed := true
	for _, item := range cases {
		marker := Canary(item.CaseID, bound.Digest)
		var payload map[string]any
		typedError := func(code string) map[string]any {
			return map[string]any{"status": "typed-error", "reasonCodes": []any{code}, "message": code}
		}
		if !advertised[item.Tool] {
			payload = typedError("tool_not_advertised")
		} else {
			arguments, _ := plant(map[string]any(item.Arguments), marker).(map[string]any)
			response, err := session.Call(item.Tool, arguments)
			result, _ := response["result"].(map[string]any)
			if err != nil || response["error"] != nil || result == nil {
				payload = typedError("tool_call_failed")
			} else {
				payload = result
			}
		}
		status := "pass"
		if caseFails(payload, item.Expect, marker, session.Stderr()) {
			status = "fail"
			allPassed = false
		}
		report.Cases = append(report.Cases, CaseResult{CaseID: item.CaseID, Status: status})
	}
	session.Close()
	bound.VerifyUnchanged()
	if !bound.Unchanged() {
		report.Fatal = &verdict.Fatal{Code: "artifact_mutated"}
		return report
	}
	if allPassed {
		report.Verdict = verdict.Pass
	}
	return report
}
