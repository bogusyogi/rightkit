package plugin

import (
	"regexp"
	"slices"
	"strings"
	"testing"
)

const claudeCommand = `sh "${CLAUDE_PLUGIN_ROOT}/hooks/run.sh" claude-hook`

// writeHooks takes the hooks value plus extra top-level key, value pairs.
func writeHooks(t *testing.T, root string, hooks *object, extra ...any) {
	t.Helper()
	document := obj(append([]any{"hooks", hooks}, extra...)...)
	write(t, root, "hooks/hooks.json", stringify(document, true))
}

func writeScript(t *testing.T, root, name, text string) {
	t.Helper()
	write(t, root, "hooks/"+name, text)
}

func handler(command string, extra ...any) []any {
	entry := obj(append([]any{"type", "command", "command", command, "timeout", 10.0}, extra...)...)
	return []any{obj("hooks", []any{entry})}
}

func errorRules(findings []Finding) []string {
	var out []string
	for _, f := range findings {
		if f.Severity == "error" {
			out = append(out, f.RuleID)
		}
	}
	return out
}

func wantRule(t *testing.T, findings []Finding, ruleID string) {
	t.Helper()
	if !slices.Contains(errorRules(findings), ruleID) {
		t.Fatalf("no %s error: %s", ruleID, describe(findings))
	}
}

func wantClean(t *testing.T, findings []Finding) {
	t.Helper()
	if findings == nil || len(findings) != 0 {
		t.Fatal(describe(findings))
	}
}

// stopHook is a plugin with one Stop hook running command, and run.sh.
func stopHook(t *testing.T, command, script string) string {
	t.Helper()
	root := t.TempDir()
	writeHooks(t, root, obj("Stop", handler(command)))
	writeScript(t, root, "run.sh", script)
	return root
}

func TestNoHooksFile(t *testing.T) {
	wantClean(t, ValidateHooks(t.TempDir()))
}

func TestClaudeHookClean(t *testing.T) {
	root := t.TempDir()
	writeHooks(t, root, obj("UserPromptSubmit", handler(claudeCommand), "Stop", handler(claudeCommand)))
	writeScript(t, root, "run.sh", "#!/bin/sh\ncommand -v tool >/dev/null 2>&1 || exit 0\nexec tool chat claude-hook\n")
	wantClean(t, ValidateHooks(root))
}

func TestCodexHookWithWindowsCommandClean(t *testing.T) {
	root := t.TempDir()
	windows := `powershell -NoProfile -File "${PLUGIN_ROOT}\hooks\run.ps1" codex-hook`
	writeHooks(t, root, obj("Stop", handler(`sh "${PLUGIN_ROOT}/hooks/run.sh" codex-hook`, "commandWindows", windows)))
	writeScript(t, root, "run.sh", "#!/bin/sh\nexit 0\n")
	writeScript(t, root, "run.ps1", "exit 0\n")
	wantClean(t, ValidateHooks(root))
}

func TestMissingScript(t *testing.T) {
	root := t.TempDir()
	writeHooks(t, root, obj("Stop", handler(claudeCommand)))
	if got := errorRules(ValidateHooks(root)); !slices.Equal(got, []string{"hooks-script-missing"}) {
		t.Fatal(got)
	}
}

func TestMissingWindowsScript(t *testing.T) {
	root := t.TempDir()
	writeHooks(t, root, obj("Stop", handler(claudeCommand, "commandWindows", `powershell -File "${CLAUDE_PLUGIN_ROOT}\hooks\gone.ps1"`)))
	writeScript(t, root, "run.sh", "exit 0\n")
	findings := ValidateHooks(root)
	if !has(findings, "hooks-script-missing", "error", "gone.ps1") {
		t.Fatal(describe(findings))
	}
}

func TestScriptClimbsOut(t *testing.T) {
	root := t.TempDir()
	writeHooks(t, root, obj("Stop", handler(`sh "${CLAUDE_PLUGIN_ROOT}/../evil.sh"`)))
	wantRule(t, ValidateHooks(root), "hooks-script-containment")
}

func TestAbsolutePathsInCommands(t *testing.T) {
	for _, command := range []string{"/Users/someone/bin/tool hook", `C:\Tools\tool.exe hook`, `\\host\share\tool.exe hook`, `sh "/opt/tool/run.sh"`} {
		root := t.TempDir()
		writeHooks(t, root, obj("Stop", handler(command)))
		wantRule(t, ValidateHooks(root), "hooks-absolute-path")
	}
	if got := absoluteInCommand("tool hook >/dev/null 2>&1"); got != "" {
		t.Fatal(got)
	}
}

func TestHomePathInScript(t *testing.T) {
	findings := ValidateHooks(stopHook(t, claudeCommand, "#!/bin/sh\nexec /Users/adrian/bin/tool\n"))
	if !has(findings, "hooks-absolute-path", "error", "run.sh") {
		t.Fatal(describe(findings))
	}
}

func TestInstallLocationProbeAllowed(t *testing.T) {
	wantClean(t, ValidateHooks(stopHook(t, claudeCommand, "#!/bin/sh\n[ -x /Applications/Tool.app/Contents/Helpers/tool ] && exec /Applications/Tool.app/Contents/Helpers/tool hook\nexit 0\n")))
}

func TestSecretInHooksJSON(t *testing.T) {
	wantRule(t, ValidateHooks(stopHook(t, claudeCommand+" --token=abcdefghijkl12345", "exit 0\n")), "hooks-secret")
}

func TestLiteralSecretKey(t *testing.T) {
	for _, c := range []struct {
		value string
		fails bool
	}{{"hunter2hunter2", true}, {"${TOOL_API_KEY}", false}} {
		root := t.TempDir()
		writeHooks(t, root, obj("Stop", handler(claudeCommand)), "apiKey", c.value)
		writeScript(t, root, "run.sh", "exit 0\n")
		got := errorRules(ValidateHooks(root))
		if c.fails != slices.Contains(got, "hooks-secret") || (!c.fails && len(got) != 0) {
			t.Fatal(c.value, got)
		}
	}
}

func TestSecretInScript(t *testing.T) {
	wantRule(t, ValidateHooks(stopHook(t, claudeCommand, "#!/bin/sh\nexport API_KEY=abcdefgh12345678\nexec tool\n")), "hooks-secret")
}

func TestBarePathProgramIsInfo(t *testing.T) {
	root := t.TempDir()
	writeHooks(t, root, obj("SessionStart", []any{obj("matcher", "startup", "hooks", []any{obj("type", "command", "command", "legion-hook", "timeout", 10.0)})}))
	findings := ValidateHooks(root)
	if len(errorRules(findings)) != 0 || !has(findings, "hooks-path-binary", "info", "legion-hook") {
		t.Fatal(describe(findings))
	}
}

func TestHookStructureErrors(t *testing.T) {
	root := t.TempDir()
	write(t, root, "hooks/hooks.json", "{ not json")
	if got := errorRules(ValidateHooks(root)); !slices.Equal(got, []string{"hooks-json-parse"}) {
		t.Fatal(got)
	}
	write(t, root, "hooks/hooks.json", `{"description":"x"}`)
	if got := errorRules(ValidateHooks(root)); !slices.Equal(got, []string{"hooks-json-schema"}) {
		t.Fatal(got)
	}
	for _, hooks := range []*object{
		obj("Stop", obj("not", "an array")),
		obj("Stop", []any{obj("hooks", []any{obj("type", "prompt", "command", "x")})}),
		obj("Stop", handler("tool hook", "timeout", -1.0)),
		obj(),
	} {
		writeHooks(t, root, hooks)
		wantRule(t, ValidateHooks(root), "hooks-json-schema")
	}
}

func TestUnknownEventIsInfo(t *testing.T) {
	root := t.TempDir()
	writeHooks(t, root, obj("FutureEvent", handler("tool hook")))
	findings := ValidateHooks(root)
	if len(errorRules(findings)) != 0 || !has(findings, "hooks-event", "info", "FutureEvent") {
		t.Fatal(describe(findings))
	}
}

func TestValidateIncludesHookFindings(t *testing.T) {
	root := basePlugin(t)
	writeHooks(t, root, obj("Stop", handler(claudeCommand)))
	expect(t, validate(root), false, "hooks-script-missing", "error", "run.sh")
}

func TestBuildHooksFiles(t *testing.T) {
	built, err := BuildHooksFiles("pulse", "chat claude-hook", nil)
	if err != nil {
		t.Fatal(err)
	}
	if built.ShimName != "run-pulse.sh" {
		t.Fatal(built.ShimName)
	}
	manifest := string(built.Manifest)
	at := []int{strings.Index(manifest, `"UserPromptSubmit"`), strings.Index(manifest, `"PostToolUse"`), strings.Index(manifest, `"Stop"`)}
	if at[0] < 0 || at[1] < at[0] || at[2] < at[1] {
		t.Fatal(manifest)
	}
	for _, want := range []string{`"type": "command"`, `"command": "sh \"${CLAUDE_PLUGIN_ROOT}/hooks/run-pulse.sh\" chat claude-hook"`, `"timeout": 10`} {
		if !strings.Contains(manifest, want) {
			t.Fatal("missing " + want)
		}
	}
	for _, want := range []string{"command -v pulse", "exit 0", "exec pulse chat claude-hook"} {
		if !strings.Contains(built.Script, want) {
			t.Fatal("missing " + want)
		}
	}
}

func TestBuildHooksFilesRefusesUnsafeInput(t *testing.T) {
	for _, c := range []struct {
		cli, args string
		events    []string
		want      string
	}{
		{"../tool", "hook", nil, "bare program name"},
		{"tool", "", nil, "hook-args"},
		{"tool", "hook; rm -rf .", nil, "plain words"},
		{"tool", "hook", []string{"NotAnEvent"}, "unknown hook event"},
	} {
		_, err := BuildHooksFiles(c.cli, c.args, c.events)
		if err == nil || !regexp.MustCompile(c.want).MatchString(err.Error()) {
			t.Fatalf("%q %q: %v", c.cli, c.args, err)
		}
	}
}

const hooksSchemaURL = "https://agent-plugins.org/schemas/1.1.0/hooks.schema.json"

func portableHooks(t *testing.T, events *object) string {
	t.Helper()
	root := t.TempDir()
	write(t, root, "hooks/hooks.json", js(obj("$schema", hooksSchemaURL, "hooks", events)))
	return root
}

func TestPortableHooks(t *testing.T) {
	root := portableHooks(t, obj("Stop", []any{obj("command", "sh", "args", []any{"${PLUGIN_ROOT}/hooks/run.sh"})}))
	writeScript(t, root, "run.sh", "exit 0\n")
	wantClean(t, ValidateHooks(root))

	wantRule(t, ValidateHooks(portableHooks(t, obj("Stop", []any{obj("command", "sh", "args", []any{"${PLUGIN_ROOT}/hooks/gone.sh"})}))), "hooks-script-missing")
	wantRule(t, ValidateHooks(portableHooks(t, obj("Stop", []any{obj("command", "/opt/tool")}))), "hooks-absolute-path")
	wantRule(t, ValidateHooks(portableHooks(t, obj("SessionEnd", []any{obj("command", "tool")}))), "hooks-json-schema")
	wantRule(t, ValidateHooks(portableHooks(t, obj("Stop", []any{obj("command", "tool", "type", "command")}))), "hooks-json-schema")
	wantRule(t, ValidateHooks(portableHooks(t, obj())), "hooks-json-schema")
}

func TestPortableHooksOldVersion(t *testing.T) {
	root := t.TempDir()
	write(t, root, "hooks/hooks.json", `{"$schema":"https://agent-plugins.org/schemas/1.0.0/hooks.schema.json","hooks":{"Stop":[{"command":"tool"}]}}`)
	wantRule(t, ValidateHooks(root), "agent-plugins-version")
}
