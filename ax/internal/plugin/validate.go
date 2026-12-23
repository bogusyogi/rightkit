package plugin

// Validates a repo's plugin layout: plugin.json / mcp.json against the pinned
// agent-plugins.org schemas, plus path-safety rules the schemas cannot express
// (plugin-root containment, ${PLUGIN_ROOT}/${PLUGIN_DATA} expansion). Unknown
// top-level fields are reported and ignored; every other violation is fatal.

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/bogusyogi/rightkit/ax/internal/pathsafe"
)

// ValidateOptions tunes ValidateRepoLayout.
type ValidateOptions struct{ SkipDescriptionGate bool }

// Layout is which plugin layout a root uses.
type Layout string

const (
	LayoutPortable     Layout = "portable"
	LayoutClaudeNative Layout = "claude-native"
	LayoutCodexNative  Layout = "codex-native"
	LayoutNone         Layout = "none"
)

// ValidateResult is the outcome of ValidateRepoLayout.
type ValidateResult struct {
	Valid    bool      `json:"valid"`
	Layout   Layout    `json:"layout"`
	Findings []Finding `json:"findings"`
}

// Only these two placeholders exist in mcp.json; pathsafe.HasPlaceholder is
// wider and would exempt "/x/${HOME}" from the hazard check.
var pluginPlaceholder = regexp.MustCompile(`\$\{PLUGIN_(ROOT|DATA)\}`)

var hostManifests = []struct {
	host   string
	rel    string
	layout Layout
}{
	{"claude", ".claude-plugin/plugin.json", LayoutClaudeNative},
	{"codex", ".codex-plugin/plugin.json", LayoutCodexNative},
}

func exists(path string) bool {
	_, err := os.Stat(path)
	return err == nil
}

func readJSONFile(path string) (any, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	return decodeOrdered(data)
}

// pathCandidates lists every path-bearing field: command, cwd, args and env.
func pathCandidates(server *object) [][2]string {
	var out [][2]string
	if command, ok := server.str("command"); ok {
		out = append(out, [2]string{"command", command})
	}
	if cwd, ok := server.str("cwd"); ok && cwd != "" {
		out = append(out, [2]string{"cwd", cwd})
	}
	args, _ := server.value("args").([]any)
	for i, raw := range args {
		if arg, ok := raw.(string); ok {
			out = append(out, [2]string{fmt.Sprintf("args[%d]", i), arg})
		}
	}
	env, _ := server.value("env").(*object)
	if env != nil {
		for _, key := range env.keys {
			if value, ok := env.vals[key].(string); ok {
				out = append(out, [2]string{"env." + key, value})
			}
		}
	}
	return out
}

func mcpPathSafety(manifest any, pluginRoot string) []Finding {
	var findings []Finding
	root, _ := manifest.(*object)
	servers, _ := root.value("mcpServers").(*object)
	if servers == nil {
		return findings
	}
	// Expansion must use an absolute root: with a relative one,
	// "${PLUGIN_ROOT}/../.." folds back inside and passes.
	absoluteRoot, err := filepath.Abs(pluginRoot)
	if err != nil {
		absoluteRoot = pluginRoot
	}
	for _, serverName := range servers.keys {
		server, _ := servers.vals[serverName].(*object)
		for _, candidate := range pathCandidates(server) {
			field, value := candidate[0], candidate[1]
			expanded := value
			hasPlaceholder := pluginPlaceholder.MatchString(value)
			if hasPlaceholder {
				expanded = strings.ReplaceAll(expanded, "${PLUGIN_ROOT}", absoluteRoot)
				expanded = strings.ReplaceAll(expanded, "${PLUGIN_DATA}", filepath.Join(absoluteRoot, ".data"))
			} else if hazard := pathsafe.DescribeHazard(value); hazard != "" {
				findings = append(findings, newFinding(
					"plugin-path-containment", "error", "mcp.json path escapes the plugin root",
					fmt.Sprintf("mcpServers.%s.%s = %s (%s, not anchored to ${PLUGIN_ROOT}/${PLUGIN_DATA})", serverName, field, quoteJSON(value), hazard),
					"reference paths via ${PLUGIN_ROOT}/${PLUGIN_DATA}, or a plain relative path with no '..' segments, instead of an absolute, UNC, drive-relative, or parent-escaping path",
				))
				continue
			}
			// Also for bare tokens: a same-directory name can be a symlink out.
			if pathsafe.ResolvesOutsideRoot(expanded, absoluteRoot) {
				findings = append(findings, newFinding(
					"plugin-path-containment", "error", "mcp.json path escapes the plugin root",
					fmt.Sprintf("mcpServers.%s.%s = %s (resolves outside the plugin root, directly or via a symlinked directory)", serverName, field, quoteJSON(value)),
					"keep this path, and every symlinked directory component in it, inside the plugin root",
				))
			}
		}
	}
	return findings
}

// Plugin metadata must not pin a loopback endpoint or carry a literal bearer
// secret. RE2 has no lookahead, so the trailing boundary is consumed instead,
// which is the same for a yes/no match.
const loopbackHost = `(?:127(?:\.\d{1,3}){3}|localhost|0\.0\.0\.0|\[::1\])`

var (
	loopbackPattern = regexp.MustCompile(`(?i)://(?:[^/@` + jsSpaceClass + `]*@)?` + loopbackHost + `(?:$|[^a-z0-9.-])|(?:^|[^a-z0-9.-])` + loopbackHost + `:\d{2,5}(?:$|[^0-9])`)
	secretLeaf      = regexp.MustCompile(`(?i)(bearer|secret|token|password|passwd|api[_-]?key|authorization)`)
	envReference    = regexp.MustCompile(`^[` + jsSpaceClass + `]*(Bearer[` + jsSpaceClass + `]+)?(\$\{[A-Za-z_][A-Za-z0-9_]*(:-[^}]*)?\}|\$[A-Za-z_][A-Za-z0-9_]*)[` + jsSpaceClass + `]*$`)
	literalBearer   = regexp.MustCompile(`(?i)^[` + jsSpaceClass + `]*Bearer[` + jsSpaceClass + `]+[^` + jsSpaceClass + `]+`)
	envName         = regexp.MustCompile(`^[A-Z][A-Z0-9_]*$`)
	arrayIndex      = regexp.MustCompile(`\[\d+\]$`)
)

// LintPluginMetadata walks every string of a decoded manifest.
func LintPluginMetadata(manifest any, label string) []Finding {
	var findings []Finding
	var walk func(value any, path string)
	walk = func(value any, path string) {
		switch v := value.(type) {
		case string:
			parts := strings.Split(arrayIndex.ReplaceAllString(path, ""), ".")
			leaf := parts[len(parts)-1]
			if loopbackPattern.MatchString(v) {
				findings = append(findings, newFinding(
					"plugin-metadata-loopback-endpoint", "error", label+" hard-codes a loopback endpoint",
					label+":"+path+" = "+quoteJSON(v),
					"resolve the endpoint at runtime (environment variable or discovery) instead of writing a loopback host or port into plugin metadata",
				))
			}
			reference := envReference.MatchString(v)
			bearer := literalBearer.MatchString(v) && !reference
			secret := secretLeaf.MatchString(leaf) && jsTrim(v) != "" && !reference && !pluginPlaceholder.MatchString(v) && !envName.MatchString(v)
			if bearer || secret {
				findings = append(findings, newFinding(
					"plugin-metadata-literal-secret", "error", label+" carries a literal bearer token or secret",
					label+":"+path+" = <redacted>",
					"reference the secret as ${ENV_VAR} (or a bare environment variable name) and read it at runtime; never commit the value",
				))
			}
		case []any:
			for i, item := range v {
				walk(item, fmt.Sprintf("%s[%d]", path, i))
			}
		case *object:
			for _, key := range v.keys {
				child := key
				if path != "" {
					child = path + "." + key
				}
				walk(v.vals[key], child)
			}
		case map[string]any:
			// Same order as stringify: sorted keys.
			converted, err := decodeOrdered([]byte(stringify(v, false)))
			if err == nil {
				walk(converted, path)
			}
		}
	}
	walk(manifest, "")
	return findings
}

// DetectLayout says which layout a plugin root uses: the portable layout
// (plugin.json at the root) or a host-native one.
func DetectLayout(repoPath string) Layout {
	if exists(filepath.Join(repoPath, "plugin.json")) {
		return LayoutPortable
	}
	for _, entry := range hostManifests {
		if exists(filepath.Join(repoPath, filepath.FromSlash(entry.rel))) {
			return entry.layout
		}
	}
	return LayoutNone
}

var namePattern = regexp.MustCompile(`^[a-z0-9]([a-z0-9.-]*[a-z0-9])?$`)

func validName(name string) bool {
	return namePattern.MatchString(name) && !strings.Contains(name, "--") && !strings.Contains(name, "..") && len(name) <= 64
}

// Host manifests are looser than the portable schema, so they get the checks
// every host shares.
func validateHostManifest(repoPath, rel, portableName string) []Finding {
	document, err := readJSONFile(filepath.Join(repoPath, filepath.FromSlash(rel)))
	if err != nil {
		return []Finding{newFinding("plugin-host-manifest", "error", rel+" is not valid JSON", err.Error(), "fix the JSON syntax error")}
	}
	manifest, ok := document.(*object)
	if !ok {
		return []Finding{newFinding("plugin-host-manifest", "error", rel+" must be a JSON object", rel, "write a manifest object")}
	}
	var findings []Finding
	rawName, hasName := manifest.get("name")
	name, isString := rawName.(string)
	if !isString || !validName(name) {
		evidence := ""
		if hasName {
			evidence = stringify(rawName, false)
		}
		findings = append(findings, newFinding("plugin-host-manifest", "error", rel+" needs a lowercase kebab-case name of at most 64 characters", evidence, "set name to match the plugin directory/skill naming"))
	} else if portableName != "" && name != portableName {
		findings = append(findings, newFinding("plugin-host-name-mismatch", "error", rel+" name differs from plugin.json", name+" vs "+portableName, "keep one plugin name across host manifests"))
	}
	for _, field := range []string{"version", "description"} {
		if raw, present := manifest.get(field); present {
			if text, isText := raw.(string); !isText || jsTrim(text) == "" {
				findings = append(findings, newFinding("plugin-host-manifest", "error", rel+" "+field+" must be a non-empty string", field, "set "+field+" to a string or remove it"))
			}
		}
	}
	return append(findings, LintPluginMetadata(manifest, rel)...)
}

func validateSkills(repoPath string, descriptionGate bool) []Finding {
	var findings []Finding
	skillsDir := filepath.Join(repoPath, "skills")
	var names []string
	if info, err := os.Stat(skillsDir); err == nil && info.IsDir() {
		entries, err := os.ReadDir(skillsDir)
		if err != nil {
			findings = append(findings, newFinding("plugin-skill-file", "error", "skills/ cannot be read", err.Error(), "make the directory readable"))
		}
		for _, entry := range entries {
			// "." and "_" prefixes (_shared, .audit) hold shared assets, not skills.
			name := entry.Name()
			if strings.HasPrefix(name, ".") || strings.HasPrefix(name, "_") {
				continue
			}
			// A dangling symlink stays listed, so it is reported as lacking SKILL.md.
			target, err := os.Stat(filepath.Join(skillsDir, name))
			if err != nil || target.IsDir() {
				names = append(names, name)
			}
		}
	}
	if len(names) == 0 {
		findings = append(findings, newFinding("plugin-skills-present", "info", "no skills/<name>/SKILL.md discovered", skillsDir, "add at least one skills/<name>/SKILL.md if this plugin exposes a skill"))
	}
	for _, name := range names {
		skillPath := filepath.Join(skillsDir, name, "SKILL.md")
		label := "skills/" + name + "/SKILL.md"
		if !exists(skillPath) {
			findings = append(findings, newFinding("plugin-skill-file", "error", "skills/"+name+"/ has no SKILL.md", skillPath, "add "+label))
		} else if descriptionGate {
			data, err := os.ReadFile(skillPath)
			if err != nil {
				findings = append(findings, newFinding("plugin-skill-file", "error", label+" cannot be read", err.Error(), "make it a readable file"))
				continue
			}
			findings = append(findings, CheckSkillDescription(string(data), name, label)...)
		}
	}
	return findings
}

// ValidateRepoLayout validates one plugin root.
func ValidateRepoLayout(repoPath string, opts ValidateOptions) ValidateResult {
	findings := []Finding{}
	layout := DetectLayout(repoPath)
	pins, err := LoadPinnedSchemas()
	if err != nil {
		findings = append(findings, newFinding("agent-plugins-pins", "error", "pinned schemas cannot be trusted", err.Error(), "restore the vendored schemas"))
		return ValidateResult{Valid: false, Layout: layout, Findings: findings}
	}
	portableName := ""

	pluginJSONPath := filepath.Join(repoPath, "plugin.json")
	switch layout {
	case LayoutNone:
		findings = append(findings, newFinding("plugin-json-present", "error", "plugin.json is required for agent-plugins.org packaging", pluginJSONPath, "run `right-ax plugin init <repo>` to scaffold plugin.json"))
	case LayoutPortable:
		manifest, err := readJSONFile(pluginJSONPath)
		if err != nil {
			findings = append(findings, newFinding("plugin-json-parse", "error", "plugin.json is not valid JSON", err.Error(), "fix the JSON syntax error"))
		} else {
			findings = append(findings, checkSchema("plugin-json-schema", "plugin.json", "plugin.schema.json", manifest, pins.Plugin)...)
			root, _ := manifest.(*object)
			portableName, _ = root.str("name")
			findings = append(findings, LintPluginMetadata(manifest, "plugin.json")...)
		}
	}
	if layout != LayoutNone {
		for _, entry := range hostManifests {
			if layout == entry.layout || (layout == LayoutPortable && exists(filepath.Join(repoPath, filepath.FromSlash(entry.rel)))) {
				findings = append(findings, validateHostManifest(repoPath, entry.rel, portableName)...)
			}
		}
	}

	findings = append(findings, validateSkills(repoPath, !opts.SkipDescriptionGate)...)
	findings = append(findings, ValidateHooks(repoPath)...)
	findings = append(findings, validateRootHooks(repoPath)...)
	findings = append(findings, validateAgents(repoPath)...)

	mcpJSONPath := filepath.Join(repoPath, "mcp.json")
	if exists(mcpJSONPath) {
		manifest, err := readJSONFile(mcpJSONPath)
		if err != nil {
			findings = append(findings, newFinding("mcp-json-parse", "error", "mcp.json is not valid JSON", err.Error(), "fix the JSON syntax error"))
		} else {
			findings = append(findings, checkSchema("mcp-json-schema", "mcp.json", "mcp.schema.json", manifest, pins.Mcp)...)
			findings = append(findings, mcpPathSafety(manifest, repoPath)...)
			findings = append(findings, LintPluginMetadata(manifest, "mcp.json")...)
		}
	}

	valid := true
	for _, item := range findings {
		if item.Severity == "error" {
			valid = false
		}
	}
	return ValidateResult{Valid: valid, Layout: layout, Findings: findings}
}
