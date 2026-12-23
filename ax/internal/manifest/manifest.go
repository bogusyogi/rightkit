// Package manifest loads and validates a repository's .rightax.json. Every
// command that needs the per-repo contract goes through Load, so an invalid
// manifest fails the same way everywhere.
package manifest

import (
	"crypto/sha256"
	_ "embed"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/bogusyogi/rightkit/ax/internal/schema"
)

// FileName is the manifest's name at the root of a repository.
const FileName = ".rightax.json"

// SchemaVersion is the only manifest shape this right-ax reads.
const SchemaVersion = 3

//go:embed manifest.schema.json
var schemaJSON []byte

// Program is a command the gates start: an adapter, a verifier or a judge.
type Program struct {
	Command string   `json:"command"`
	Args    []string `json:"args"`
	PassEnv []string `json:"passEnv,omitempty"`
}

// MCP is the product's MCP server, started from the artifact.
type MCP struct {
	Command    string   `json:"command"`
	Args       []string `json:"args"`
	Cwd        string   `json:"cwd"`
	Tools      *int     `json:"tools,omitempty"`
	PassEnv    []string `json:"passEnv,omitempty"`
	ProbeTools []string `json:"probeTools,omitempty"` // tools probed although they do not declare readOnlyHint
}

// CLICommand is one subcommand the product says is safe to run with --help,
// and, when JSON is set, safe to run as written and expected to print JSON.
type CLICommand struct {
	Args []string `json:"args"`
	JSON bool     `json:"json,omitempty"`
}

// CLI is the product's command-line program, started from the artifact in an
// empty working directory. Commands absent means "not declared"; an empty
// list means the program has no subcommands.
type CLI struct {
	Command   string       `json:"command"`
	Args      []string     `json:"args,omitempty"`
	PassEnv   []string     `json:"passEnv,omitempty"`
	TimeoutMs int          `json:"timeoutMs,omitempty"`
	Commands  []CLICommand `json:"commands"`
}

type Surfaces struct {
	MCP *MCP `json:"mcp,omitempty"`
	CLI *CLI `json:"cli,omitempty"`
}

type Plugin struct {
	Name   string   `json:"name,omitempty"`
	Skills []string `json:"skills,omitempty"`
}

// Adapter runs one real agent for the behavioral matrix.
type Adapter struct {
	ID      string   `json:"id"`
	Model   string   `json:"model"`
	Version string   `json:"version"`
	Command string   `json:"command"`
	Args    []string `json:"args"`
	PassEnv []string `json:"passEnv,omitempty"`
}

type Limits struct {
	TimeoutMs    int     `json:"timeoutMs"`
	MaxToolCalls int     `json:"maxToolCalls"`
	MaxTokens    int     `json:"maxTokens"`
	MaxCostUsd   float64 `json:"maxCostUsd"`
}

// Matrix is the real-agent behavioral run. Verifier reads the final state of
// a trial's workspace; the agent's own account of it is never trusted.
type Matrix struct {
	Adapters       []Adapter `json:"adapters"`
	TrialsPerAgent int       `json:"trialsPerAgent"`
	Limits         Limits    `json:"limits"`
	Verifier       Program   `json:"verifier"`
	Judge          *Program  `json:"judge,omitempty"`
}

type Adversarial struct {
	CasesDir string `json:"casesDir"`
	Gate     string `json:"gate"`
}

type Ax struct {
	ScenariosDir          string                    `json:"scenariosDir"`
	GeneratedPaths        []string                  `json:"generatedPaths,omitempty"`
	Matrix                *Matrix                   `json:"matrix,omitempty"`
	Adversarial           *Adversarial              `json:"adversarial,omitempty"`
	ConformanceExamples   map[string]map[string]any `json:"conformanceExamples,omitempty"`
	Gates                 map[string]string         `json:"gates"`
	ClaimBoundaryRequired bool                      `json:"claimBoundaryRequired,omitempty"`
}

// Manifest is a valid .rightax.json.
type Manifest struct {
	SchemaVersion int      `json:"schemaVersion"`
	Surfaces      Surfaces `json:"surfaces"`
	Plugin        *Plugin  `json:"plugin,omitempty"`
	Ax            Ax       `json:"ax"`
}

// Configured reports whether the manifest names a severity for the gate.
func (m *Manifest) Configured(gate string) bool {
	if m == nil {
		return false
	}
	_, ok := m.Ax.Gates[gate]
	return ok
}

// Severity returns the gate's configured severity, or fallback.
func (m *Manifest) Severity(gate, fallback string) string {
	if m != nil {
		if severity, ok := m.Ax.Gates[gate]; ok {
			return severity
		}
	}
	return fallback
}

// Schema returns the decoded manifest schema.
func Schema() any {
	decoded, err := schema.Decode(schemaJSON)
	if err != nil {
		panic("manifest schema is not valid JSON: " + err.Error())
	}
	return decoded
}

// PathFor returns where a repository's manifest lives.
func PathFor(repoPath string) string { return filepath.Join(repoPath, FileName) }

var globCharacters = regexp.MustCompile(`[*?\[\]{}]`)
var driveLetter = regexp.MustCompile(`^[A-Za-z]:`)

func generatedPathErrors(m *Manifest) []string {
	var out []string
	for _, value := range m.Ax.GeneratedPaths {
		bad := value == "" || strings.Contains(value, `\`) || strings.HasPrefix(value, "/") || driveLetter.MatchString(value)
		for _, part := range strings.Split(value, "/") {
			if part == "" || part == "." || part == ".." || globCharacters.MatchString(part) {
				bad = true
			}
		}
		if bad {
			out = append(out, fmt.Sprintf("$.ax.generatedPaths: invalid exact repo-relative POSIX path %q", value))
		}
	}
	return out
}

// Fingerprint identifies what an adapter actually runs, apart from its id.
func (a Adapter) Fingerprint() string {
	args := a.Args
	if args == nil {
		args = []string{}
	}
	identity, _ := json.Marshal(struct {
		Model   string   `json:"model"`
		Version string   `json:"version"`
		Command string   `json:"command"`
		Args    []string `json:"args"`
	}{strings.TrimSpace(a.Model), strings.TrimSpace(a.Version), strings.TrimSpace(a.Command), args})
	sum := sha256.Sum256(identity)
	return hex.EncodeToString(sum[:])
}

// NormalizedID is the adapter id as it is counted: two ids that differ only
// in case are one agent. The schema already limits ids to printable ASCII.
func (a Adapter) NormalizedID() string { return strings.ToLower(strings.TrimSpace(a.ID)) }

func matrixErrors(m *Manifest) []string {
	if m.Ax.Matrix == nil {
		return nil
	}
	var out []string
	ids := map[string]bool{}
	fingerprints := map[string]bool{}
	for index, adapter := range m.Ax.Matrix.Adapters {
		id := adapter.NormalizedID()
		if ids[id] {
			out = append(out, fmt.Sprintf("$.ax.matrix.adapters[%d].id: duplicate normalized adapter id %q", index, id))
		}
		ids[id] = true
		if strings.TrimSpace(adapter.Command) == "" {
			out = append(out, fmt.Sprintf("$.ax.matrix.adapters[%d].command: must be a non-blank string", index))
		}
		fingerprint := adapter.Fingerprint()
		if fingerprints[fingerprint] {
			out = append(out, "$.ax.matrix.adapters: duplicate execution identity")
		}
		fingerprints[fingerprint] = true
	}
	return out
}

// Result is what Load found. Manifest is nil unless Errors is empty.
type Result struct {
	Manifest *Manifest
	Errors   []string
	Path     string
}

// Load reads and validates the manifest of repoPath.
func Load(repoPath string) Result {
	path := PathFor(repoPath)
	data, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return Result{Errors: []string{fmt.Sprintf("%s not found at %s", FileName, path)}, Path: path}
	}
	if err != nil {
		return Result{Errors: []string{fmt.Sprintf("%s cannot be read: %v", FileName, err)}, Path: path}
	}
	return parse(data, path)
}

func parse(data []byte, path string) Result {
	decoded, err := schema.Decode(data)
	if err != nil {
		return Result{Errors: []string{fmt.Sprintf("%s is not valid JSON: %v", FileName, err)}, Path: path}
	}
	if object, ok := decoded.(map[string]any); ok {
		if found, isNumber := object["schemaVersion"].(float64); isNumber && found != SchemaVersion {
			return Result{Errors: []string{fmt.Sprintf("$.schemaVersion: this right-ax reads schemaVersion %d, found %v; see the right-ax README, \"The manifest\", for what changed", SchemaVersion, found)}, Path: path}
		}
	}
	checked := schema.Validate(decoded, Schema())
	if !checked.Valid {
		return Result{Errors: checked.Errors, Path: path}
	}
	if len(checked.Unsupported) > 0 {
		return Result{Errors: []string{"manifest schema uses keywords the validator cannot check: " + strings.Join(checked.Unsupported, ", ")}, Path: path}
	}
	var m Manifest
	if err := json.Unmarshal(data, &m); err != nil {
		return Result{Errors: []string{fmt.Sprintf("%s does not fit the manifest shape: %v", FileName, err)}, Path: path}
	}
	semantic := append(generatedPathErrors(&m), matrixErrors(&m)...)
	if len(semantic) > 0 {
		return Result{Errors: semantic, Path: path}
	}
	return Result{Manifest: &m, Errors: []string{}, Path: path}
}
