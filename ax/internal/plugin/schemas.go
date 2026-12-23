package plugin

import (
	"crypto/sha256"
	"embed"
	"encoding/json"
	"fmt"
	"regexp"
	"strings"

	"github.com/bogusyogi/rightkit/ax/internal/schema"
)

// SpecVersion is the one pinned agent-plugins.org version.
const SpecVersion = "1.1.0"

const schemaBase = "https://agent-plugins.org/schemas/"

//go:embed schemas/*.json
var schemaFiles embed.FS

// Pins is schemas/pins.json.
type Pins struct {
	SchemaVersion int               `json:"schemaVersion"`
	SpecVersion   string            `json:"specVersion"`
	Source        string            `json:"source"`
	Note          string            `json:"note"`
	Files         map[string]string `json:"files"`
}

// Schemas holds the pinned schemas, decoded and digest-verified.
type Schemas struct {
	Plugin any
	Mcp    any
	Hooks  any
	Pins   Pins
}

// LoadPinnedSchemas reads the embedded schemas and verifies their pins.
func LoadPinnedSchemas() (Schemas, error) {
	return loadSchemas(func(name string) ([]byte, error) { return schemaFiles.ReadFile("schemas/" + name) })
}

func loadSchemas(read func(string) ([]byte, error)) (Schemas, error) {
	var out Schemas
	data, err := read("pins.json")
	if err != nil {
		return out, err
	}
	if err := json.Unmarshal(data, &out.Pins); err != nil {
		return out, err
	}
	if out.Pins.SpecVersion != SpecVersion {
		return out, fmt.Errorf("plugin/schemas/pins.json names specVersion %q, expected %q", out.Pins.SpecVersion, SpecVersion)
	}
	load := func(name string) (any, error) {
		raw, err := read(name)
		if err != nil {
			return nil, err
		}
		digest := fmt.Sprintf("sha256:%x", sha256.Sum256(raw))
		if pinned := out.Pins.Files[name]; digest != pinned {
			return nil, fmt.Errorf("plugin/schemas/%s does not match pinned digest (invariant I4): expected %s, got %s", name, pinned, digest)
		}
		return schema.Decode(raw)
	}
	if out.Plugin, err = load("plugin.schema.json"); err != nil {
		return out, err
	}
	if out.Mcp, err = load("mcp.schema.json"); err != nil {
		return out, err
	}
	if out.Hooks, err = load("hooks.schema.json"); err != nil {
		return out, err
	}
	return out, nil
}

var unknownTopLevel = regexp.MustCompile(`^\$: unexpected property `)

// otherVersion returns the agent-plugins version a document declares when it is
// not the pinned one, or "".
func otherVersion(document any, file string) string {
	root, _ := document.(*object)
	declared, _ := root.str("$schema")
	rest, found := strings.CutPrefix(declared, schemaBase)
	if !found {
		return ""
	}
	version, name, found := strings.Cut(rest, "/")
	if !found || name != file || version == SpecVersion {
		return ""
	}
	return version
}

// checkSchema validates one manifest against a pinned schema. A manifest that
// declares another spec version gets one finding saying so instead of the
// mismatches that would follow from it.
func checkSchema(ruleID, label, file string, document, pinned any) []Finding {
	if version := otherVersion(document, file); version != "" {
		root, _ := document.(*object)
		declared, _ := root.str("$schema")
		return []Finding{newFinding(
			"agent-plugins-version",
			"error",
			fmt.Sprintf("%s targets agent-plugins %s; only %s is pinned", label, version, SpecVersion),
			fmt.Sprintf("%s: $schema = %s", label, quoteJSON(declared)),
			fmt.Sprintf("set $schema to %s%s/%s and fix what that schema then reports", schemaBase, SpecVersion, file),
		)}
	}
	result := schema.Validate(plain(document), pinned)
	var findings []Finding
	for _, message := range result.Errors {
		if unknownTopLevel.MatchString(message) {
			findings = append(findings, newFinding(ruleID, "info", "unknown top-level field (reported, not fatal)", message, "remove or rename the field, or ignore if intentional forward-compat"))
		} else {
			findings = append(findings, newFinding(ruleID, "error", "schema violation", message, "fix the manifest to satisfy the pinned agent-plugins.org "+SpecVersion+" schema"))
		}
	}
	for _, keyword := range result.Unsupported {
		findings = append(findings, newFinding(ruleID, "error", "schema conformance is unproven: the validator does not implement a keyword", label+": "+keyword, "report this to the right-ax owner"))
	}
	return findings
}
