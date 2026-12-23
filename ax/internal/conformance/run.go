package conformance

import (
	"time"

	"github.com/bogusyogi/rightkit/ax/internal/artifact"
	"github.com/bogusyogi/rightkit/ax/internal/manifest"
	"github.com/bogusyogi/rightkit/ax/internal/redact"
	"github.com/bogusyogi/rightkit/ax/internal/verdict"
)

// Profiles a caller may ask for.
const (
	ProfileAll = "all"
	ProfileMCP = "mcp"
	ProfileCLI = "cli"
)

// Report is the conformance gate's result across the profiles that ran.
type Report struct {
	SchemaVersion  int                `json:"schemaVersion"`
	Gate           string             `json:"gate"`
	Artifact       *artifact.Artifact `json:"artifact"`
	ArtifactDigest string             `json:"artifactDigest,omitempty"`
	MCP            *MCPReport         `json:"mcp"`
	CLI            *CLIReport         `json:"cli"`
	Fatal          *verdict.Fatal     `json:"fatal"`
	Verdict        verdict.Verdict    `json:"verdict"`
}

// Options selects what to run.
type Options struct {
	RepoPath     string
	Manifest     *manifest.Manifest
	ArtifactRoot string
	Timeout      time.Duration // per MCP request; 0 means 60s
	Profile      string        // ProfileAll when empty
}

// Run runs every declared surface's profile, or the one asked for.
func Run(options Options) *Report {
	report := &Report{SchemaVersion: 3, Gate: "conformance", Verdict: verdict.Fail}
	m := options.Manifest
	profile := options.Profile
	if profile == "" {
		profile = ProfileAll
	}
	wantMCP := (profile == ProfileAll || profile == ProfileMCP) && m != nil && m.Surfaces.MCP != nil
	wantCLI := (profile == ProfileAll || profile == ProfileCLI) && m != nil && m.Surfaces.CLI != nil
	if !wantMCP && !wantCLI {
		report.Fatal = &verdict.Fatal{Code: "no_surface", Message: ".rightax.json declares no surface for the " + profile + " conformance profile"}
		return report
	}
	bound, err := artifact.Resolve(options.RepoPath, options.ArtifactRoot)
	if err != nil {
		report.Fatal = &verdict.Fatal{Code: "invalid_artifact", Message: redact.Text(err.Error())}
		return report
	}
	report.Artifact = bound
	report.ArtifactDigest = bound.Digest

	var verdicts []verdict.Verdict
	if wantMCP {
		report.MCP = RunMCP(m, bound, options.Timeout)
		verdicts = append(verdicts, report.MCP.Verdict)
	}
	if wantCLI {
		report.CLI = RunCLI(m, bound)
		verdicts = append(verdicts, report.CLI.Verdict)
	}
	bound.VerifyUnchanged()
	if !bound.Unchanged() {
		report.Fatal = &verdict.Fatal{Code: "artifact_mutated", Message: "the artifact changed while the gate ran"}
		return report
	}
	report.Verdict = verdict.Combine(verdicts...)
	return report
}
