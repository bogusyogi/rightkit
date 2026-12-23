package plugin

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

const pluginSchemaURL = "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json"
const mcpSchemaURL = "https://agent-plugins.org/schemas/1.1.0/mcp.schema.json"

func write(t *testing.T, root, rel, text string) {
	t.Helper()
	path := filepath.Join(root, filepath.FromSlash(rel))
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(text), 0o644); err != nil {
		t.Fatal(err)
	}
}

func js(value any) string { return stringify(value, false) }

// basePlugin is a temp root holding a minimal valid plugin.json.
func basePlugin(t *testing.T) string {
	t.Helper()
	root := t.TempDir()
	write(t, root, "plugin.json", js(obj("$schema", pluginSchemaURL, "name", "ok-name")))
	return root
}

func has(findings []Finding, ruleID, severity, evidence string) bool {
	for _, f := range findings {
		if f.RuleID == ruleID && (severity == "" || f.Severity == severity) && strings.Contains(f.Evidence, evidence) {
			return true
		}
	}
	return false
}

func validate(root string) ValidateResult { return ValidateRepoLayout(root, ValidateOptions{}) }

func expect(t *testing.T, result ValidateResult, valid bool, ruleID, severity, evidence string) {
	t.Helper()
	if result.Valid != valid {
		t.Fatalf("valid = %v, want %v: %s", result.Valid, valid, describe(result.Findings))
	}
	if ruleID != "" && !has(result.Findings, ruleID, severity, evidence) {
		t.Fatalf("no %s/%s finding with %q: %s", ruleID, severity, evidence, describe(result.Findings))
	}
}

func describe(findings []Finding) string {
	var out []string
	for _, f := range findings {
		out = append(out, f.Severity+" "+f.RuleID+" "+f.Evidence)
	}
	return strings.Join(out, "\n")
}

func link(t *testing.T, target, path string) {
	t.Helper()
	if err := os.Symlink(target, path); err != nil {
		t.Fatal("this test needs symlink support: " + err.Error())
	}
}

func TestScaffoldValidateRoundTrip(t *testing.T) {
	root := t.TempDir()
	write(t, root, "package.json", js(obj("name", "widget-tool", "version", "1.0.0", "description", "Manage widgets with the widget-tool CLI; use when the user asks to list widgets, create a widget, or delete a widget.")))
	result, err := ScaffoldPlugin(root, ScaffoldOptions{McpCommand: "node server.mjs"})
	if err != nil {
		t.Fatal(err)
	}
	if len(result.Written) != 3 {
		t.Fatalf("written = %v", result.Written)
	}
	for _, file := range result.Written {
		if !exists(file) {
			t.Fatal("missing " + file)
		}
	}
	checked := validate(root)
	expect(t, checked, true, "", "", "")
	if len(checked.Findings) != 0 {
		t.Fatal(describe(checked.Findings))
	}
}

func TestNameWithDoubleDash(t *testing.T) {
	root := t.TempDir()
	write(t, root, "plugin.json", js(obj("$schema", pluginSchemaURL, "name", "bad--name")))
	expect(t, validate(root), false, "plugin-json-schema", "error", "$.name")
}

func TestMissingSchema(t *testing.T) {
	root := t.TempDir()
	write(t, root, "plugin.json", `{"name":"ok-name"}`)
	expect(t, validate(root), false, "plugin-json-schema", "", "missing required property $schema")
}

func TestUnknownFieldIsInfo(t *testing.T) {
	root := t.TempDir()
	write(t, root, "plugin.json", js(obj("$schema", pluginSchemaURL, "name", "ok-name", "totallyUnknownField", true)))
	expect(t, validate(root), true, "plugin-json-schema", "info", "unexpected property totallyUnknownField")
}

func TestNullManifestIsNotValid(t *testing.T) {
	root := t.TempDir()
	write(t, root, "plugin.json", "null")
	expect(t, validate(root), false, "plugin-json-schema", "error", "expected type object")
}

func TestOldSchemaVersion(t *testing.T) {
	root := t.TempDir()
	write(t, root, "plugin.json", `{"$schema":"https://agent-plugins.org/schemas/1.0.0/plugin.schema.json","name":"ok-name","repository":{"url":"x"}}`)
	result := validate(root)
	expect(t, result, false, "agent-plugins-version", "error", "1.0.0/plugin.schema.json")
	if has(result.Findings, "plugin-json-schema", "", "") {
		t.Fatal(describe(result.Findings))
	}
}

func mcpRepo(t *testing.T, server *object) string {
	t.Helper()
	root := basePlugin(t)
	full := obj("type", "stdio", "command", "node")
	for _, key := range server.keys {
		full.set(key, server.vals[key])
	}
	write(t, root, "mcp.json", js(obj("$schema", mcpSchemaURL, "mcpServers", obj("main", full))))
	return root
}

func TestPlaceholderEscape(t *testing.T) {
	root := mcpRepo(t, obj("cwd", "${PLUGIN_ROOT}/../../etc"))
	expect(t, validate(root), false, "plugin-path-containment", "error", ".cwd")
}

func TestPlaceholderEscapeWithRelativeRoot(t *testing.T) {
	root := mcpRepo(t, obj("cwd", "${PLUGIN_ROOT}/../../etc"))
	t.Chdir(filepath.Dir(root))
	expect(t, validate(filepath.Base(root)), false, "plugin-path-containment", "error", ".cwd")
}

func TestContainedData(t *testing.T) {
	root := mcpRepo(t, obj("args", []any{"server.mjs"}, "env", obj("DATA_DIR", "${PLUGIN_DATA}/cache")))
	expect(t, validate(root), true, "", "", "")
}

func TestPathHazards(t *testing.T) {
	cases := []struct {
		name     string
		server   *object
		evidence string
	}{
		{"drive-relative cwd", obj("cwd", "C:escape-from-root"), "drive-relative"},
		{"parent arg", obj("args", []any{"../../outside/server.mjs"}), "traversal"},
		{"absolute arg", obj("args", []any{"/etc/passwd"}), "absolute path"},
		{"UNC arg", obj("args", []any{`\\evil-host\share\server.mjs`}), "UNC path"},
		{"parent command", obj("command", "../../outside/node"), ".command"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			expect(t, validate(mcpRepo(t, c.server)), false, "plugin-path-containment", "error", c.evidence)
		})
	}
}

func TestBareExecutableNotFlagged(t *testing.T) {
	expect(t, validate(mcpRepo(t, obj("args", []any{"server.mjs", "--flag"}))), true, "", "", "")
}

func TestDirectorySymlinkEscape(t *testing.T) {
	outside := t.TempDir()
	write(t, outside, "server.mjs", "// outside\n")
	root := mcpRepo(t, obj("args", []any{"linked/server.mjs"}))
	link(t, outside, filepath.Join(root, "linked"))
	expect(t, validate(root), false, "plugin-path-containment", "error", "symlink")
}

func TestBareFileSymlinkEscape(t *testing.T) {
	outside := t.TempDir()
	write(t, outside, "server.mjs", "// outside\n")
	root := mcpRepo(t, obj("args", []any{"file-link.mjs"}))
	link(t, filepath.Join(outside, "server.mjs"), filepath.Join(root, "file-link.mjs"))
	expect(t, validate(root), false, "plugin-path-containment", "error", "symlink")
}

func TestSkillDirWithoutSkillFile(t *testing.T) {
	root := basePlugin(t)
	if err := os.MkdirAll(filepath.Join(root, "skills", "empty"), 0o755); err != nil {
		t.Fatal(err)
	}
	expect(t, validate(root), false, "plugin-skill-file", "error", "SKILL.md")
}

func TestLoopbackEndpoint(t *testing.T) {
	for _, value := range []string{"http://127.0.0.1:8123/mcp", "http://localhost:3000", "127.0.0.1:9000", "ws://[::1]:4000/x"} {
		expect(t, validate(mcpRepo(t, obj("args", []any{"--endpoint", value}))), false, "plugin-metadata-loopback-endpoint", "error", "")
	}
}

func TestLiteralSecretNeverEchoed(t *testing.T) {
	literal := "sk-live-abcdef123456"
	for _, env := range []*object{obj("MEMBRANE_TOKEN", literal), obj("AUTH_HEADER", "Bearer "+literal)} {
		result := validate(mcpRepo(t, obj("env", env)))
		expect(t, result, false, "plugin-metadata-literal-secret", "error", "<redacted>")
		if strings.Contains(describe(result.Findings), literal) {
			t.Fatal("secret echoed")
		}
	}
}

func TestEnvReferencesAndProseAccepted(t *testing.T) {
	root := mcpRepo(t, obj("env", obj("MEMBRANE_TOKEN", "${MEMBRANE_TOKEN}", "AUTH_HEADER", "Bearer ${MEMBRANE_TOKEN}", "API_KEY", "MEMBRANE_API_KEY", "ENDPOINT", "${MEMBRANE_ENDPOINT}")))
	write(t, root, "plugin.json", js(obj("$schema", pluginSchemaURL, "name", "ok-name", "description", "Talks to the local app on localhost at runtime.")))
	expect(t, validate(root), true, "", "", "")
}

func TestHostManifestsLinted(t *testing.T) {
	root := t.TempDir()
	write(t, root, ".claude-plugin/plugin.json", `{"name":"ok-name","mcpServers":{"m":{"url":"http://localhost:8080/mcp"}}}`)
	expect(t, validate(root), false, "plugin-metadata-loopback-endpoint", "error", "")
}

func TestPinnedSchemasLoad(t *testing.T) {
	if _, err := LoadPinnedSchemas(); err != nil {
		t.Fatal(err)
	}
}

func TestTamperedSchemaFailsPin(t *testing.T) {
	for _, target := range []string{"plugin.schema.json", "mcp.schema.json", "hooks.schema.json"} {
		_, err := loadSchemas(func(name string) ([]byte, error) {
			data, err := schemaFiles.ReadFile("schemas/" + name)
			if name == target {
				data = append(append([]byte{}, data...), ' ')
			}
			return data, err
		})
		if err == nil || !strings.Contains(err.Error(), target+" does not match pinned digest") {
			t.Fatalf("%s: %v", target, err)
		}
	}
}
