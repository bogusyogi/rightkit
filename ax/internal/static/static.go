// Package static inspects a product's declared contract without calling any
// tool: the live tools/list payload (read once from the artifact's server)
// and the repository's plugin and skill files. Each rule is a function of
// what is declared, never of behaviour under call, which is conformance's
// job. Nothing here signs off; it reports.
package static

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"time"

	"github.com/bogusyogi/rightkit/ax/internal/artifact"
	"github.com/bogusyogi/rightkit/ax/internal/manifest"
	"github.com/bogusyogi/rightkit/ax/internal/mcp"
	"github.com/bogusyogi/rightkit/ax/internal/plugin"
	"github.com/bogusyogi/rightkit/ax/internal/redact"
	"github.com/bogusyogi/rightkit/ax/internal/verdict"
)

// Finding is one rule's result for one subject.
type Finding struct {
	RuleID      string  `json:"ruleId"`
	Severity    string  `json:"severity"`
	Status      string  `json:"status"` // pass | fail | not-applicable | unverifiable | report
	Claim       string  `json:"claim"`
	Evidence    string  `json:"evidence"`
	Remediation *string `json:"remediation"`
}

// Report is the static gate's result.
type Report struct {
	SchemaVersion  int                `json:"schemaVersion"`
	Gate           string             `json:"gate"`
	Artifact       *artifact.Artifact `json:"artifact"`
	ArtifactDigest string             `json:"artifactDigest,omitempty"`
	ToolCount      int                `json:"toolCount"`
	Rules          []Finding          `json:"rules"`
	Fatal          *verdict.Fatal     `json:"fatal"`
	Unproven       []string           `json:"unproven"`
	Verdict        verdict.Verdict    `json:"verdict"`
}

func finding(ruleID, severity, status, claim, evidence, remediation string) Finding {
	out := Finding{RuleID: ruleID, Severity: severity, Status: status, Claim: claim, Evidence: evidence}
	if remediation != "" {
		out.Remediation = &remediation
	}
	return out
}

func quote(value any) string {
	if value == nil {
		return "undefined"
	}
	data, err := json.Marshal(value)
	if err != nil {
		return fmt.Sprint(value)
	}
	return string(data)
}

func clip(text string, max int) string {
	runes := []rune(text)
	if len(runes) > max {
		return string(runes[:max])
	}
	return text
}

func properties(schemaNode map[string]any) map[string]any {
	out, _ := schemaNode["properties"].(map[string]any)
	return out
}

func sortedNames(m map[string]any) []string {
	names := make([]string, 0, len(m))
	for name := range m {
		names = append(names, name)
	}
	sort.Strings(names)
	return names
}

// Rule 1: a small distinct tool set; no two tools with the same description.
func rule1(tools []mcp.Tool) []Finding {
	const claim = "no semantic-duplicate tools"
	if len(tools) == 0 {
		return []Finding{finding("static-1-tool-set", "info", "not-applicable", claim, "no tools to compare", "")}
	}
	byDescription := map[string][]string{}
	var order []string
	for _, tool := range tools {
		key := strings.ToLower(strings.TrimSpace(tool.Description))
		if key == "" {
			continue
		}
		if _, seen := byDescription[key]; !seen {
			order = append(order, key)
		}
		byDescription[key] = append(byDescription[key], tool.Name)
	}
	var duplicates []string
	for _, key := range order {
		if names := byDescription[key]; len(names) > 1 {
			duplicates = append(duplicates, strings.Join(names, "="))
		}
	}
	if len(duplicates) > 0 {
		return []Finding{finding("static-1-tool-set", "error", "fail", claim, "identical descriptions: "+strings.Join(duplicates, ", "), "merge or differentiate the duplicate tools' descriptions and behavior")}
	}
	return []Finding{finding("static-1-tool-set", "info", "pass", claim, fmt.Sprintf("%d tools, %d distinct descriptions", len(tools), len(byDescription)), "")}
}

// Rule 2: the wire description says when to use the tool and when not to.
// A lexical heuristic over common phrasings, not a semantic check.
var (
	whenToUse    = regexp.MustCompile(`(?i)\buse (this|it)?\s*when\b|\bwhen to use\b|\bbest (for|when)\b|\bideal for\b|\bdesigned for\b|\bsuited for\b|\buse (this|it) to\b|\bfor use when\b`)
	whenNotToUse = regexp.MustCompile(`(?i)\bdo not use\b|\bdon'?t use\b|\bnever use\b|\bwhen not to use\b|\bnot for\b|\bavoid (for|using|when)\b|\bnot (suited|recommended) for\b|\bshould not be used\b`)
)

func rule2(tools []mcp.Tool) []Finding {
	out := []Finding{}
	for _, tool := range tools {
		status, remediation := "fail", fmt.Sprintf("add when-to-use and when-NOT-to-use guidance to the %s tools/list description itself, not only to docs", tool.Name)
		if whenToUse.MatchString(tool.Description) && whenNotToUse.MatchString(tool.Description) {
			status, remediation = "pass", ""
		}
		out = append(out, finding("static-2-wire-description", "error", status, "wire description states when-to-use and when-NOT-to-use", fmt.Sprintf("%s: description=%s", tool.Name, quote(clip(tool.Description, 160))), remediation))
	}
	return out
}

// Rule 3: input schemas reject unknown fields.
func rule3(tools []mcp.Tool) []Finding {
	out := []Finding{}
	for _, tool := range tools {
		additional, present := tool.InputSchema["additionalProperties"]
		allowed, isBool := additional.(bool)
		status, remediation := "fail", fmt.Sprintf("set additionalProperties:false on %s's inputSchema (strictObject)", tool.Name)
		if isBool && !allowed {
			status, remediation = "pass", ""
		}
		var shown any
		if present {
			shown = additional
		}
		out = append(out, finding("static-3-strict-input-schema", "error", status, "inputSchema rejects unknown fields (additionalProperties:false)", fmt.Sprintf("%s: additionalProperties=%s", tool.Name, quote(shown)), remediation))
	}
	return out
}

// Rule 4: an output schema is advertised. Whether real results match it is
// conformance's check.
func rule4(tools []mcp.Tool) []Finding {
	out := []Finding{}
	for _, tool := range tools {
		if tool.OutputSchema != nil {
			out = append(out, finding("static-4-output-schema", "warning", "pass", "outputSchema is advertised", tool.Name+": outputSchema=present", ""))
		} else {
			out = append(out, finding("static-4-output-schema", "warning", "fail", "outputSchema is advertised", tool.Name+": outputSchema=absent", "advertise an outputSchema for "+tool.Name))
		}
	}
	return out
}

// Rule 5: invocation status, domain outcome and claim boundary are separate
// machine-readable fields.
var outcomeFields = []string{"state", "status", "outcome", "reasonCode"}

func rule5(tools []mcp.Tool, m *manifest.Manifest) []Finding {
	if m == nil || !m.Ax.ClaimBoundaryRequired {
		return []Finding{finding("static-5-claim-boundary", "info", "not-applicable", "claim boundary is machine-readable and separate from invocation/outcome", ".rightax.json ax.claimBoundaryRequired=false", "")}
	}
	out := []Finding{}
	for _, tool := range tools {
		outputProperties := properties(tool.OutputSchema)
		boundary, hasBoundary := outputProperties["claimBoundary"].(map[string]any)
		shapeOK := hasBoundary
		if hasBoundary {
			boundaryProperties := properties(boundary)
			required := map[string]bool{}
			if list, ok := boundary["required"].([]any); ok {
				for _, item := range list {
					if name, isString := item.(string); isString {
						required[name] = true
					}
				}
			}
			for _, key := range []string{"status", "cleanClaimAllowed", "safeClaims", "prohibitedClaims", "gaps"} {
				if _, declared := boundaryProperties[key]; !declared && !required[key] {
					shapeOK = false
				}
			}
		}
		hasOutcome := false
		for _, key := range outcomeFields {
			if _, declared := outputProperties[key]; declared {
				hasOutcome = true
			}
		}
		status, remediation := "fail", fmt.Sprintf("advertise a distinct domain-outcome field (%s) and an outputSchema.claimBoundary object with status/cleanClaimAllowed/safeClaims/prohibitedClaims/gaps for %s", strings.Join(outcomeFields, "|"), tool.Name)
		if hasBoundary && shapeOK && hasOutcome {
			status, remediation = "pass", ""
		}
		out = append(out, finding("static-5-claim-boundary", "error", status, "claimBoundary is a separate, machine-readable field from domain outcome", fmt.Sprintf("%s: claimBoundary=%t(shapeOk=%t) outcomeField=%t", tool.Name, hasBoundary, shapeOK, hasOutcome), remediation))
	}
	return out
}

var ignoredDirectories = map[string]bool{"node_modules": true, ".git": true, "target": true, "dist": true, "build": true, "out": true, "coverage": true, ".next": true, "vendor": true}

var sourceFile = regexp.MustCompile(`\.(mjs|js|ts|mts|cts|go|rs|py|swift|kt)$`)

// Hit is one source file that holds every token of a set.
type Hit struct {
	Path   string
	Tokens []string
}

// GrepRepoForTokens looks through up to maxFiles source files for files that
// contain every token of a set. It is lexical evidence only.
func GrepRepoForTokens(repoPath string, tokenSets [][]string, maxFiles int) []Hit {
	if maxFiles <= 0 {
		maxFiles = 400
	}
	var hits []Hit
	stack := []string{repoPath}
	visited := 0
	for len(stack) > 0 && visited < maxFiles {
		dir := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		entries, err := os.ReadDir(dir)
		if err != nil {
			continue
		}
		for _, entry := range entries {
			name := entry.Name()
			path := filepath.Join(dir, name)
			if entry.IsDir() {
				if !ignoredDirectories[name] && !strings.HasPrefix(name, ".audit") {
					stack = append(stack, path)
				}
				continue
			}
			if !entry.Type().IsRegular() || !sourceFile.MatchString(name) {
				continue
			}
			visited++
			data, err := os.ReadFile(path)
			if err == nil {
				text := string(data)
				for _, tokens := range tokenSets {
					all := true
					for _, token := range tokens {
						if !strings.Contains(text, token) {
							all = false
							break
						}
					}
					if all {
						rel, _ := filepath.Rel(repoPath, path)
						hits = append(hits, Hit{Path: filepath.ToSlash(rel), Tokens: tokens})
					}
				}
			}
			if visited >= maxFiles {
				break
			}
		}
	}
	sort.Slice(hits, func(i, j int) bool { return hits[i].Path < hits[j].Path })
	return hits
}

func hitPaths(hits []Hit) string {
	paths := make([]string, len(hits))
	for index, hit := range hits {
		paths[index] = hit.Path
	}
	return strings.Join(paths, ", ")
}

// Rule 6: typed errors carry a stable code, a retryable flag and remediation.
// Three words in one file prove nothing about what an error path returns, so
// this never reports "pass": the proof is conformance's typedErrorContract check.
func rule6(repoPath string) []Finding {
	const claim = "typed errors carry stable code, retryable flag, and remediation"
	hits := GrepRepoForTokens(repoPath, [][]string{{"code", "retryable", "remediation"}}, 0)
	if len(hits) == 0 {
		return []Finding{finding("static-6-typed-errors", "error", "fail", claim, "no source file declares code+retryable+remediation together", "return a typed error envelope with code/retryable/remediation for every failure path")}
	}
	return []Finding{finding("static-6-typed-errors", "error", "unverifiable", claim, "lexical evidence only (not proof): "+hitPaths(hits), "confirm with `right-ax ax conformance` that typed errors are actually returned on the wire; a source-text match does not prove this")}
}

// Rule 7: bounded output declares truncation receipts and continuation cursors.
func rule7(tools []mcp.Tool) []Finding {
	const claim = "bounded output declares truncation receipts and continuation cursors"
	withBoth := 0
	for _, tool := range tools {
		declared := properties(tool.OutputSchema)
		_, truncated := declared["truncated"]
		_, continuation := declared["continuationCursor"]
		_, next := declared["nextCursor"]
		if truncated && (continuation || next) {
			withBoth++
		}
	}
	status, remediation := "report", "advertise truncated + continuationCursor/nextCursor on any tool that can return more results than it emits"
	switch {
	case len(tools) == 0:
		status, remediation = "not-applicable", ""
	case withBoth > 0:
		status, remediation = "pass", ""
	}
	return []Finding{finding("static-7-bounded-output", "warning", status, claim, fmt.Sprintf("%d/%d tools declare truncated+cursor fields", withBoth, len(tools)), remediation)}
}

// Rule 8: opaque handles over arbitrary paths; no model-selectable filesystem root.
var (
	safePathLikeNames = map[string]bool{"anchor": true, "repoId": true, "cursor": true}
	pathLikeName      = regexp.MustCompile(`(?i)^(path|filePath|file|repoRoot|root|dir|directory)$`)
)

func rule8(tools []mcp.Tool) []Finding {
	const claim = "no model-selectable arbitrary filesystem root"
	if len(tools) == 0 {
		return []Finding{finding("static-8-opaque-handles", "info", "not-applicable", claim, "no tools to inspect", "")}
	}
	out := []Finding{}
	for _, tool := range tools {
		declared := properties(tool.InputSchema)
		for _, name := range sortedNames(declared) {
			if safePathLikeNames[name] || !pathLikeName.MatchString(name) {
				continue
			}
			property, _ := declared[name].(map[string]any)
			constrained := property["enum"] != nil || property["pattern"] != nil || property["const"] != nil
			kind := "unknown"
			if declaredType, ok := property["type"].(string); ok {
				kind = declaredType
			}
			status, remediation := "fail", fmt.Sprintf("replace %s.%s with an opaque handle (id/enum/anchor) instead of an unconstrained filesystem path", tool.Name, name)
			if constrained {
				status, remediation = "pass", ""
			}
			out = append(out, finding("static-8-opaque-handles", "error", status, claim, fmt.Sprintf("%s.%s: type=%s constrained=%t", tool.Name, name, kind, constrained), remediation))
		}
	}
	if len(out) == 0 {
		out = append(out, finding("static-8-opaque-handles", "info", "pass", claim, "no path-like input properties found", ""))
	}
	return out
}

// Rule 9: each operation declares its effects, by MCP annotations or a
// conventional effects module.
var effectKeys = []string{"reads", "writes", "executesProjectCode", "network", "installsSoftware", "destructive", "idempotent", "approval"}

func findEffectsModule(repoPath string) string {
	for _, rel := range []string{"mcp/effects.mjs", "effects.mjs", "effects.json", "ax/effects.mjs"} {
		path := filepath.Join(repoPath, rel)
		if _, err := os.Stat(path); err == nil {
			return path
		}
	}
	return ""
}

func rule9(tools []mcp.Tool, repoPath string) []Finding {
	effectsPath := findEffectsModule(repoPath)
	effectsText := ""
	if effectsPath != "" {
		if data, err := os.ReadFile(effectsPath); err == nil {
			effectsText = string(data)
		}
	}
	namesAnEffect := false
	for _, key := range effectKeys {
		if strings.Contains(effectsText, key) {
			namesAnEffect = true
		}
	}
	shown := effectsPath
	if shown == "" {
		shown = "none found"
	}
	out := []Finding{}
	for _, tool := range tools {
		viaAnnotations := false
		for _, key := range []string{"readOnlyHint", "destructiveHint", "idempotentHint"} {
			if _, declared := tool.Annotations[key]; declared {
				viaAnnotations = true
			}
		}
		// A tool's name beside an effect word in a file is not a bound
		// declaration, so the module alone is never a pass.
		viaModule := effectsText != "" && namesAnEffect && strings.Contains(effectsText, tool.Name)
		status, remediation := "fail", fmt.Sprintf("advertise MCP annotations (readOnlyHint/destructiveHint/idempotentHint) or declare %s in an effects module covering %s", tool.Name, strings.Join(effectKeys, "/"))
		switch {
		case viaAnnotations:
			status, remediation = "pass", ""
		case viaModule:
			status, remediation = "unverifiable", fmt.Sprintf("%s has lexical evidence only in %s; confirm it is a real, bound effect declaration, or advertise MCP annotations instead", tool.Name, effectsPath)
		}
		out = append(out, finding("static-9-effect-declarations", "error", status, "each operation declares its effect profile", fmt.Sprintf("%s: annotations=%t effectsModule=%t(%s)", tool.Name, viaAnnotations, viaModule, shown), remediation))
	}
	return out
}

// Rule 10: long-running operations expose task semantics or document the omission.
var (
	longRunning       = regexp.MustCompile(`(?i)\b(long[- ]running|background job|asynchronous job)\b`)
	synchronousOnly   = regexp.MustCompile(`(?i)synchronous only|no task semantics`)
	skillToolMention  = regexp.MustCompile("`([a-z][a-z0-9_]*_[a-z0-9_]+)`")
	referencedPathRef = regexp.MustCompile("`((?:\\.{0,2}/)?[\\w.-]+(?:/[\\w.-]+)+\\.[a-zA-Z0-9]+)`")
)

func rule10(tools []mcp.Tool, repoPath string) []Finding {
	const claim = "long-running operations expose task semantics or document the omission"
	documented := false
	if data, err := os.ReadFile(filepath.Join(repoPath, "SKILL.md")); err == nil {
		documented = synchronousOnly.Match(data)
	}
	out := []Finding{}
	for _, tool := range tools {
		if !longRunning.MatchString(tool.Description) {
			out = append(out, finding("static-10-long-running", "info", "not-applicable", claim, tool.Name+": no long-running language in description", ""))
			continue
		}
		declared := properties(tool.OutputSchema)
		hasTaskField := declared["taskId"] != nil || declared["jobId"] != nil
		status, remediation := "fail", fmt.Sprintf("add taskId/jobId polling semantics to %s, or document the synchronous-only omission in SKILL.md", tool.Name)
		if hasTaskField || documented {
			status, remediation = "pass", ""
		}
		out = append(out, finding("static-10-long-running", "warning", status, claim, fmt.Sprintf("%s: taskField=%t documentedOmission=%t", tool.Name, hasTaskField, documented), remediation))
	}
	return out
}

// Rule 11: no secret material in errors, logs or egress. The word "redact" in
// a source file is not a working redaction layer, so this never reports "pass".
func rule11(repoPath string) []Finding {
	const claim = "no secret material in errors, logs, or egress"
	hits := GrepRepoForTokens(repoPath, [][]string{{"redact"}}, 0)
	if len(hits) == 0 {
		return []Finding{finding("static-11-no-secrets", "warning", "report", claim, "no redaction helper found in source", "add a redaction layer before any tool result/error leaves the process, and prove it with a known-secret corpus in ax/adversarial coverage")}
	}
	return []Finding{finding("static-11-no-secrets", "warning", "unverifiable", claim, "lexical evidence only (not proof): "+hitPaths(hits), "confirm the redaction layer is actually wired into every error/egress path, and prove it with a known-secret corpus in ax/adversarial coverage")}
}

func skillFiles(repoPath string) []string {
	paths := []string{filepath.Join(repoPath, "SKILL.md")}
	if entries, err := os.ReadDir(filepath.Join(repoPath, "skills")); err == nil {
		for _, entry := range entries {
			paths = append(paths, filepath.Join(repoPath, "skills", entry.Name(), "SKILL.md"))
		}
	}
	return paths
}

func relative(repoPath, path string) string {
	rel, err := filepath.Rel(repoPath, path)
	if err != nil {
		return path
	}
	return filepath.ToSlash(rel)
}

// Rule 12: a skill names no tool the server does not advertise.
func rule12(tools []mcp.Tool, repoPath string) []Finding {
	const claim = "no capability advertised without a working handler"
	if len(tools) == 0 {
		return []Finding{finding("static-12-no-phantom-capabilities", "info", "not-applicable", claim, "no live tools to compare skill references against", "")}
	}
	names := map[string]bool{}
	for _, tool := range tools {
		names[tool.Name] = true
	}
	out := []Finding{}
	for _, skillPath := range skillFiles(repoPath) {
		data, err := os.ReadFile(skillPath)
		if err != nil {
			continue
		}
		for _, match := range skillToolMention.FindAllStringSubmatch(string(data), -1) {
			name := match[1]
			if names[name] {
				continue
			}
			// Only a mention that shares a prefix with an advertised tool
			// looks like this product's own naming.
			prefix := strings.SplitN(name, "_", 2)[0] + "_"
			related := false
			for toolName := range names {
				if strings.HasPrefix(toolName, prefix) {
					related = true
				}
			}
			if !related {
				continue
			}
			out = append(out, finding("static-12-no-phantom-capabilities", "error", "fail", claim, fmt.Sprintf("%s references `%s`, which is not in the live tools/list", relative(repoPath, skillPath), name), fmt.Sprintf("remove the phantom reference or ship a working %s handler", name)))
		}
	}
	if len(out) == 0 {
		out = append(out, finding("static-12-no-phantom-capabilities", "info", "pass", claim, "no phantom tool references found in SKILL.md files", ""))
	}
	return out
}

// Rule 13: the plugin layout is valid. The skill description gate belongs to
// `right-ax plugin validate`; this rule keeps to layout.
func rule13(repoPath string) []Finding {
	result := plugin.ValidateRepoLayout(repoPath, plugin.ValidateOptions{SkipDescriptionGate: true})
	if len(result.Findings) == 0 {
		return []Finding{finding("static-13-plugin-layout", "info", "pass", "agent-plugins layout is valid", repoPath, "")}
	}
	out := []Finding{}
	for _, item := range result.Findings {
		status := "report"
		switch item.Severity {
		case "error":
			status = "fail"
		case "info":
			status = "pass"
		}
		converted := Finding{RuleID: "static-13-" + item.RuleID, Severity: item.Severity, Status: status, Claim: item.Claim, Evidence: item.Evidence, Remediation: item.Remediation}
		out = append(out, converted)
	}
	return out
}

// Rule 14: a skill references no file that does not exist. A reference is
// tried against the skill's own directory and against the package root.
func rule14(repoPath string, generatedPaths []string) []Finding {
	generated := map[string]bool{}
	for _, path := range generatedPaths {
		generated[path] = true
	}
	exists := func(path string) bool {
		_, err := os.Stat(path)
		return err == nil
	}
	out := []Finding{}
	for _, skillPath := range skillFiles(repoPath) {
		data, err := os.ReadFile(skillPath)
		if err != nil {
			continue
		}
		skillDir := filepath.Dir(skillPath)
		for _, match := range referencedPathRef.FindAllStringSubmatch(string(data), -1) {
			referenced := match[1]
			if strings.Contains(referenced, "://") || strings.HasPrefix(referenced, "http") {
				continue
			}
			found := exists(filepath.Join(skillDir, filepath.FromSlash(referenced))) || exists(filepath.Join(repoPath, filepath.FromSlash(referenced)))
			switch {
			case found:
			case generated[referenced]:
				out = append(out, finding("static-14-skill-references", "info", "pass", "generated path exemption", referenced+" is exactly declared in ax.generatedPaths", ""))
			default:
				out = append(out, finding("static-14-skill-references", "error", "fail", "SKILL.md references no nonexistent files", fmt.Sprintf("%s references `%s`, which does not exist (checked relative to both the SKILL.md's own directory and the package root)", relative(repoPath, skillPath), referenced), "remove the reference or ship the file at "+referenced))
			}
		}
	}
	if len(out) == 0 {
		out = append(out, finding("static-14-skill-references", "info", "pass", "SKILL.md references no nonexistent files", "no dangling file references found", ""))
	}
	return out
}

// Options selects what to inspect. Tools, when ToolsGiven is set, replaces
// the live tools/list (tests, and callers that already hold the list).
type Options struct {
	RepoPath     string
	Manifest     *manifest.Manifest
	ArtifactRoot string
	Tools        []mcp.Tool
	ToolsGiven   bool
	Timeout      time.Duration
}

// Run runs every static rule.
func Run(options Options) *Report {
	report := &Report{SchemaVersion: 2, Gate: "static", Rules: []Finding{}, Unproven: []string{}, Verdict: verdict.Fail}
	m := options.Manifest
	hasMCP := m != nil && m.Surfaces.MCP != nil
	if options.ArtifactRoot != "" {
		bound, err := artifact.Resolve(options.RepoPath, options.ArtifactRoot)
		if err != nil {
			report.Fatal = &verdict.Fatal{Code: "invalid_artifact", Message: redact.Text(err.Error())}
			return report
		}
		report.Artifact = bound
		report.ArtifactDigest = bound.Digest
	}
	tools := options.Tools
	if !options.ToolsGiven && hasMCP {
		if report.Artifact == nil {
			report.Fatal = &verdict.Fatal{Code: "invalid_artifact", Message: "artifact root is required"}
			return report
		}
		surface := m.Surfaces.MCP
		command, err := report.Artifact.Bind("MCP", surface.Command, surface.Args, surface.Cwd)
		if err != nil {
			report.Fatal = &verdict.Fatal{Code: "invalid_artifact", Message: redact.Text(err.Error())}
			return report
		}
		session, err := mcp.Open(mcp.Options{Command: command.Command, Args: command.Args, Cwd: command.Cwd, Timeout: options.Timeout, PassEnv: surface.PassEnv})
		if err != nil {
			report.Fatal = &verdict.Fatal{Code: "server_unreachable", Message: redact.Text(err.Error())}
			return report
		}
		session.Close()
		// A list that could not be read is not an empty list.
		if session.ToolsListError != nil {
			report.Fatal = &verdict.Fatal{Code: "tools_list_failed", Message: "tools/list could not be read to its end: " + redact.Text(quote(session.ToolsListError))}
			return report
		}
		tools = session.Tools
	}
	report.ToolCount = len(tools)

	var generated []string
	if m != nil {
		generated = m.Ax.GeneratedPaths
	}
	for _, group := range [][]Finding{
		rule1(tools), rule2(tools), rule3(tools), rule4(tools), rule5(tools, m), rule6(options.RepoPath), rule7(tools),
		rule8(tools), rule9(tools, options.RepoPath), rule10(tools, options.RepoPath), rule11(options.RepoPath),
		rule12(tools, options.RepoPath), rule13(options.RepoPath), rule14(options.RepoPath, generated),
	} {
		report.Rules = append(report.Rules, group...)
	}

	if report.Artifact != nil {
		report.Artifact.VerifyUnchanged()
		if !report.Artifact.Unchanged() {
			report.Fatal = &verdict.Fatal{Code: "artifact_mutated", Message: "the artifact changed while the gate ran"}
			return report
		}
	}
	for _, rule := range report.Rules {
		if rule.Status == "fail" {
			return report
		}
	}
	if (hasMCP || options.ToolsGiven) && len(tools) == 0 {
		report.Unproven = append(report.Unproven, "the MCP surface advertises zero tools, so no tool rule inspected anything")
		report.Verdict = verdict.Unproven
		return report
	}
	report.Verdict = verdict.Pass
	return report
}
