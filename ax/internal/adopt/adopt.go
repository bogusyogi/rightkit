// Package adopt points the shared AX engine at a product's existing harness. It
// copies no product source; it inspects the repository, emits .rightax.json and
// reports what it could not infer.
package adopt

import (
	"bytes"
	"encoding/json"
	"math"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
)

var candidateScenarioDirs = []string{"evals/ax/scenarios", "ax/scenarios", "test/ax/scenarios"}

const (
	serveHintFile = "scripts/cortex-mcp.mjs"
	manifestName  = ".rightax.json"
	artifactRoot  = "${ARTIFACT_ROOT}"
)

// Serve is an MCP serve command.
type Serve struct {
	Command string
	Args    []string
}

// Options overrides what Repo would infer.
type Options struct {
	ScenariosDir string // "" = infer
	Serve        *Serve // nil = infer
	DryRun       bool   // true = do not write .rightax.json
}

// Manifest is the .rightax.json that adoption emits.
type Manifest struct {
	SchemaVersion int      `json:"schemaVersion"`
	Surfaces      Surfaces `json:"surfaces"`
	Plugin        Plugin   `json:"plugin"`
	AX            AX       `json:"ax"`
}

type Surfaces struct {
	MCP *MCPSurface `json:"mcp,omitempty"`
}

type MCPSurface struct {
	Command string   `json:"command"`
	Args    []string `json:"args"`
	Cwd     string   `json:"cwd"`
}

type Plugin struct {
	Name *string `json:"name,omitempty"`
}

type AX struct {
	ScenariosDir          string `json:"scenariosDir,omitempty"`
	Gates                 Gates  `json:"gates"`
	ClaimBoundaryRequired bool   `json:"claimBoundaryRequired"`
}

type Gates struct {
	Static      string `json:"static"`
	Conformance string `json:"conformance"`
	Behavioral  string `json:"behavioral"`
	Adversarial string `json:"adversarial"`
}

// Finding is one thing adoption could not do.
type Finding struct {
	Code    string `json:"code"`
	Message string `json:"message"`
}

// Result is the adoption report.
type Result struct {
	Manifest Manifest  `json:"manifest"`
	Findings []Finding `json:"findings"`
	Written  []string  `json:"written"`
	Ok       bool      `json:"ok"`
}

type packageJSON struct {
	name string
	bin  json.RawMessage
}

func readPackageJSON(repoPath string) packageJSON {
	none := packageJSON{}
	data, err := os.ReadFile(filepath.Join(repoPath, "package.json"))
	if err != nil {
		return none
	}
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(data, &fields); err != nil {
		return none
	}
	result := packageJSON{bin: fields["bin"]}
	if raw, ok := fields["name"]; ok {
		// A name that is not a string is treated as absent.
		if err := json.Unmarshal(raw, &result.name); err != nil {
			result.name = ""
		}
	}
	return result
}

func arrayIndex(key string) (uint64, bool) {
	n, err := strconv.ParseUint(key, 10, 32)
	if err != nil || n == math.MaxUint32 || strconv.FormatUint(n, 10) != key {
		return 0, false
	}
	return n, true
}

// firstBinEntry is the program a package.json bin names: the string itself,
// or the first entry of the object form.
func firstBinEntry(raw json.RawMessage) (any, bool) {
	if len(raw) == 0 {
		return nil, false
	}
	var value any
	if err := json.Unmarshal(raw, &value); err != nil {
		return nil, false
	}
	switch v := value.(type) {
	case string:
		if v != "" {
			return v, true
		}
	case []any:
		if len(v) > 0 {
			return v[0], true
		}
	case map[string]any:
		key, ok := firstKey(raw)
		if ok {
			return v[key], true
		}
	}
	return nil, false
}

// firstKey is the first key in JS enumeration order: the lowest array index,
// otherwise the first key in the document.
func firstKey(raw json.RawMessage) (string, bool) {
	decoder := json.NewDecoder(bytes.NewReader(raw))
	if _, err := decoder.Token(); err != nil {
		return "", false
	}
	first, lowestKey := "", ""
	var lowest uint64
	found, indexed := false, false
	for decoder.More() {
		token, err := decoder.Token()
		if err != nil {
			return "", false
		}
		key, ok := token.(string)
		if !ok {
			return "", false
		}
		var skipped json.RawMessage
		if err := decoder.Decode(&skipped); err != nil {
			return "", false
		}
		if !found {
			first, found = key, true
		}
		if n, isIndex := arrayIndex(key); isIndex && (!indexed || n < lowest) {
			lowest, lowestKey, indexed = n, key, true
		}
	}
	if indexed {
		return lowestKey, true
	}
	return first, found
}

func isDirectory(target string) bool {
	info, err := os.Stat(target)
	return err == nil && info.IsDir()
}

func findScenariosDir(repoPath string) string {
	for _, relPath := range candidateScenarioDirs {
		if isDirectory(filepath.Join(repoPath, relPath)) {
			return relPath
		}
	}
	return ""
}

// findServe returns nil when nothing usable can be inferred.
func findServe(repoPath string, pkg packageJSON) *Serve {
	if _, err := os.Stat(filepath.Join(repoPath, serveHintFile)); err == nil {
		return &Serve{Command: "node", Args: []string{serveHintFile}}
	}
	entry, ok := firstBinEntry(pkg.bin)
	if !ok {
		return nil
	}
	target, isString := entry.(string)
	if !isString {
		return nil
	}
	return &Serve{Command: "node", Args: []string{target}}
}

var (
	absolutePath = regexp.MustCompile(`^[/\\]|^[A-Za-z]:[\\/]`)
	dotPrefix    = regexp.MustCompile(`^\.{1,2}(?:[\\/]|$)`)
	extension    = regexp.MustCompile(`\.[A-Za-z0-9]+$`)
	scopePrefix  = regexp.MustCompile(`^@[^/]+/`)
)

func isPathLike(value string) bool {
	return strings.ContainsAny(value, `/\`) || dotPrefix.MatchString(value) || extension.MatchString(value)
}

// artifactPath normalises like Node's path.posix.normalize, which keeps a
// trailing slash where path.Clean drops it.
func artifactPath(value string) string {
	slashed := strings.ReplaceAll(value, `\`, "/")
	cleaned := path.Clean(slashed)
	if strings.HasSuffix(slashed, "/") && cleaned != "/" {
		cleaned += "/"
	}
	return artifactRoot + "/" + cleaned
}

func normalizeServe(serve *Serve) (surface *MCPSurface, unsafeArg bool) {
	if serve == nil {
		return nil, false
	}
	for _, arg := range serve.Args {
		if absolutePath.MatchString(arg) {
			return nil, true
		}
		// A relative path that climbs out would leave the artifact root.
		if cleaned := path.Clean(strings.ReplaceAll(arg, `\`, "/")); isPathLike(arg) && (cleaned == ".." || strings.HasPrefix(cleaned, "../")) {
			return nil, true
		}
	}
	args := make([]string, 0, len(serve.Args))
	for _, arg := range serve.Args {
		if isPathLike(arg) {
			arg = artifactPath(arg)
		}
		args = append(args, arg)
	}
	return &MCPSurface{Command: serve.Command, Args: args, Cwd: artifactRoot}, false
}

// unescapeSeparators undoes encoding/json's escaping of U+2028 and U+2029,
// which JSON.stringify writes raw.
func unescapeSeparators(data []byte) []byte {
	out := make([]byte, 0, len(data))
	for i := 0; i < len(data); i++ {
		if data[i] != '\\' || i+1 >= len(data) {
			out = append(out, data[i])
			continue
		}
		if i+6 <= len(data) {
			switch string(data[i : i+6]) {
			case `\u2028`:
				out = append(out, "\u2028"...)
				i += 5
				continue
			case `\u2029`:
				out = append(out, "\u2029"...)
				i += 5
				continue
			}
		}
		out = append(out, data[i], data[i+1])
		i++
	}
	return out
}

func writeManifest(target string, manifest Manifest) error {
	var buffer bytes.Buffer
	encoder := json.NewEncoder(&buffer)
	encoder.SetEscapeHTML(false)
	encoder.SetIndent("", "  ")
	if err := encoder.Encode(manifest); err != nil {
		return err
	}
	return os.WriteFile(target, unescapeSeparators(buffer.Bytes()), 0o666)
}

// Repo inspects the repository and, unless opts.DryRun, writes its .rightax.json.
func Repo(repoPath string, opts Options) Result {
	pkg := readPackageJSON(repoPath)
	scenariosDir := opts.ScenariosDir
	if scenariosDir == "" {
		scenariosDir = findScenariosDir(repoPath)
	}
	candidate := opts.Serve
	if candidate == nil {
		candidate = findServe(repoPath, pkg)
	}
	findings := []Finding{}
	surface, unsafeArg := normalizeServe(candidate)
	if unsafeArg {
		findings = append(findings, Finding{Code: "unsafe_serve_arg", Message: "serve command contains a path argument that is absolute or leaves the artifact root"})
	}
	if scenariosDir == "" {
		findings = append(findings, Finding{Code: "no_scenarios_dir", Message: "no scenarios directory found under " + strings.Join(candidateScenarioDirs, ", ") + "; pass --scenarios-dir explicitly"})
	}
	if surface == nil && !unsafeArg {
		findings = append(findings, Finding{Code: "no_serve_command", Message: "could not infer an MCP serve command; pass --serve explicitly"})
	}

	manifest := Manifest{
		SchemaVersion: 3,
		Surfaces:      Surfaces{MCP: surface},
		AX: AX{
			ScenariosDir:          scenariosDir,
			Gates:                 Gates{Static: "report-only", Conformance: "report-only", Behavioral: "report-only", Adversarial: "report-only"},
			ClaimBoundaryRequired: false,
		},
	}
	if pkg.name != "" {
		name := scopePrefix.ReplaceAllString(pkg.name, "")
		manifest.Plugin.Name = &name
	}

	written := []string{}
	if !opts.DryRun {
		if err := writeManifest(filepath.Join(repoPath, manifestName), manifest); err != nil {
			findings = append(findings, Finding{Code: "manifest_write_failed", Message: err.Error()})
		} else {
			written = append(written, manifestName)
		}
	}

	return Result{Manifest: manifest, Findings: findings, Written: written, Ok: len(findings) == 0}
}
