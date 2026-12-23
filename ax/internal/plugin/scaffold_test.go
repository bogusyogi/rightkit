package plugin

import (
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
)

const scrape = "Scrape web pages into clean markdown with the scraperight CLI; use when the user asks to scrape a URL, crawl a site, or extract page content."
const pulse = "Message AI chats on paired machines through Pulse chat; use when the user mentions another machine, the Dell/Mac, a chat elsewhere, or asks to tell/ask a session on another computer."

func scaffold(t *testing.T, root string, opts ScaffoldOptions) ScaffoldResult {
	t.Helper()
	result, err := ScaffoldPlugin(root, opts)
	if err != nil {
		t.Fatal(err)
	}
	return result
}

func read(t *testing.T, root, rel string) string {
	t.Helper()
	data, err := os.ReadFile(filepath.Join(root, filepath.FromSlash(rel)))
	if err != nil {
		t.Fatal(err)
	}
	return string(data)
}

func readObject(t *testing.T, root, rel string) *object {
	t.Helper()
	document, err := decodeOrdered([]byte(read(t, root, rel)))
	if err != nil {
		t.Fatal(err)
	}
	out, ok := document.(*object)
	if !ok {
		t.Fatal(rel + " is not an object")
	}
	return out
}

func hookEventKeys(t *testing.T, root string) string {
	t.Helper()
	events, ok := readObject(t, root, "hooks/hooks.json").value("hooks").(*object)
	if !ok {
		t.Fatal("no hooks object")
	}
	return strings.Join(events.keys, ",")
}

// The golden files are what packages/ax/plugin/scaffold.mjs wrote, with only
// the $schema version moved to 1.1.0.
func TestScaffoldMatchesNodeBytes(t *testing.T) {
	root := t.TempDir()
	result := scaffold(t, root, ScaffoldOptions{Cli: "pulse", SkillDescription: pulse, HookArgs: "chat claude-hook", HookEvents: []string{"Stop"}, Version: "0.1.0", McpCommand: "pulse serve --stdio"})
	if len(result.Written) != 8 {
		t.Fatalf("written = %v", result.Written)
	}
	for _, file := range result.Written {
		rel, err := filepath.Rel(root, file)
		if err != nil {
			t.Fatal(err)
		}
		want, got := read(t, "testdata/golden", filepath.ToSlash(rel)), read(t, root, filepath.ToSlash(rel))
		// The repository stores LF only; the batch shim is written with CRLF.
		if strings.HasSuffix(rel, ".cmd") {
			want = strings.ReplaceAll(want, "\n", "\r\n")
		}
		if got != want {
			t.Errorf("%s differs:\n%q\nwant\n%q", rel, got, want)
		}
	}
}

func TestCliScaffold(t *testing.T) {
	root := t.TempDir()
	result := scaffold(t, root, ScaffoldOptions{Cli: "scraperight", SkillDescription: scrape, Commands: []string{"scrape", "crawl"}, Version: "0.1.0"})
	if len(result.Written) != 4 || exists(filepath.Join(root, "mcp.json")) || exists(filepath.Join(root, "hooks")) {
		t.Fatalf("written = %v", result.Written)
	}
	checked := validate(root)
	if !checked.Valid || checked.Layout != LayoutPortable || len(checked.Findings) != 0 {
		t.Fatal(checked.Layout, describe(checked.Findings))
	}
}

func TestHostManifestFormats(t *testing.T) {
	root := t.TempDir()
	scaffold(t, root, ScaffoldOptions{Cli: "scraperight", SkillDescription: scrape, Version: "0.1.0", Homepage: "https://example.test/scraperight"})
	portable := readObject(t, root, "plugin.json")
	if portable.value("$schema") != pluginSchemaURL || portable.value("name") != "scraperight" || portable.value("description") != scrape {
		t.Fatal(js(portable))
	}
	claude := readObject(t, root, ".claude-plugin/plugin.json")
	if got := strings.Join(claude.keys, ","); got != "name,version,description,homepage" {
		t.Fatal(got)
	}
	codex := readObject(t, root, ".codex-plugin/plugin.json")
	if codex.value("name") != "scraperight" || codex.value("skills") != "./skills/" {
		t.Fatal(js(codex))
	}
}

func TestPackageObjectsFitPinnedSchema(t *testing.T) {
	root := t.TempDir()
	write(t, root, "package.json", `{"name":"@o/widget","author":{"name":"A","extra":1},"repository":{"type":"git","url":"https://example.test/r.git"}}`)
	scaffold(t, root, ScaffoldOptions{Cli: "widget", SkillDescription: scrape})
	checked := validate(root)
	if !checked.Valid {
		t.Fatal(describe(checked.Findings))
	}
	if got := readObject(t, root, ".claude-plugin/plugin.json").value("repository"); got != "https://example.test/r.git" {
		t.Fatal(got)
	}
}

func TestCliSkillText(t *testing.T) {
	text, err := BuildCliSkillMarkdown("scraperight", "scraperight", scrape, []string{"scrape", "crawl"})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(text, "---\nname: scraperight\ndescription: Scrape web pages") {
		t.Fatal(text)
	}
	for _, want := range []string{"`scraperight --help`", "`scraperight scrape`: run `scraperight scrape --help`", "`scraperight crawl`", "command -v scraperight"} {
		if !strings.Contains(text, want) {
			t.Fatal("missing " + want)
		}
	}
	if regexp.MustCompile(`TODO|TBD|FIXME`).MatchString(text) {
		t.Fatal(text)
	}
}

func TestMcpCommandOnTopOfCliSkill(t *testing.T) {
	root := t.TempDir()
	scaffold(t, root, ScaffoldOptions{Cli: "scraperight", SkillDescription: scrape, McpCommand: "scraperight serve --stdio"})
	if !exists(filepath.Join(root, "mcp.json")) {
		t.Fatal("no mcp.json")
	}
	expect(t, validate(root), true, "", "", "")
}

func TestHookScaffold(t *testing.T) {
	root := t.TempDir()
	result := scaffold(t, root, ScaffoldOptions{Cli: "pulse", SkillDescription: pulse, HookArgs: "chat claude-hook"})
	if len(result.Written) != 7 || !exists(filepath.Join(root, "hooks", "run-pulse.sh")) {
		t.Fatalf("written = %v", result.Written)
	}
	checked := validate(root)
	if !checked.Valid || len(checked.Findings) != 0 {
		t.Fatal(describe(checked.Findings))
	}
}

func refused(t *testing.T, opts ScaffoldOptions, message string) string {
	t.Helper()
	root := t.TempDir()
	_, err := ScaffoldPlugin(root, opts)
	if err == nil || !strings.Contains(err.Error(), message) {
		t.Fatalf("error = %v, want %q", err, message)
	}
	return root
}

func TestHookEvents(t *testing.T) {
	root := t.TempDir()
	scaffold(t, root, ScaffoldOptions{Cli: "pulse", SkillDescription: pulse, HookArgs: "chat claude-hook", HookEvents: []string{"Stop"}})
	if got := hookEventKeys(t, root); got != "Stop" {
		t.Fatal(got)
	}
	refused(t, ScaffoldOptions{Cli: "pulse", SkillDescription: pulse, HookArgs: "x", HookEvents: []string{"Nope"}}, "unknown hook event")
}

func TestRejectedDescriptionWritesNothing(t *testing.T) {
	root := refused(t, ScaffoldOptions{Cli: "scraperight", SkillDescription: "A widget tool."}, "description gate")
	if exists(filepath.Join(root, "plugin.json")) || exists(filepath.Join(root, "skills")) {
		t.Fatal("something was written")
	}
}

func TestRequiredInputs(t *testing.T) {
	refused(t, ScaffoldOptions{Cli: "scraperight"}, "skill description")
	refused(t, ScaffoldOptions{Cli: "../scraperight", SkillDescription: scrape}, "bare program name")
	refused(t, ScaffoldOptions{Cli: "scraperight", SkillDescription: scrape, SkillName: "../x"}, "kebab-case")
}

func TestHooksNeedCli(t *testing.T) {
	refused(t, ScaffoldOptions{HookArgs: "chat claude-hook"}, "--cli")
}

func TestHostNativeLayouts(t *testing.T) {
	claude := t.TempDir()
	write(t, claude, ".claude-plugin/plugin.json", `{"name":"pulse","description":"Pulse Chat for Claude Code.","version":"0.1.0","author":{"name":"Orthic Labs"}}`)
	write(t, claude, "skills/pulse-bridge/SKILL.md", "---\nname: pulse-bridge\ndescription: "+pulse+"\n---\n\n# Pulse\n")
	if DetectLayout(claude) != LayoutClaudeNative {
		t.Fatal(DetectLayout(claude))
	}
	result := validate(claude)
	if !result.Valid || result.Layout != LayoutClaudeNative {
		t.Fatal(describe(result.Findings))
	}
	codex := t.TempDir()
	write(t, codex, ".codex-plugin/plugin.json", `{"name":"pulse","version":"0.1.0","skills":"./skills/"}`)
	if DetectLayout(codex) != LayoutCodexNative || !validate(codex).Valid {
		t.Fatal(describe(validate(codex).Findings))
	}
	if DetectLayout(t.TempDir()) != LayoutNone {
		t.Fatal("expected none")
	}
}

func TestHostNameMismatch(t *testing.T) {
	root := t.TempDir()
	scaffold(t, root, ScaffoldOptions{Cli: "scraperight", SkillDescription: scrape})
	write(t, root, ".claude-plugin/plugin.json", `{"name":"something-else"}`)
	expect(t, validate(root), false, "plugin-host-name-mismatch", "error", "")
}

func TestDescriptionGateSwitch(t *testing.T) {
	root := t.TempDir()
	scaffold(t, root, ScaffoldOptions{Cli: "scraperight", SkillDescription: scrape})
	skill := "skills/scraperight/SKILL.md"
	write(t, root, skill, strings.Replace(read(t, root, skill), scrape, "A widget tool.", 1))
	expect(t, validate(root), false, "skill-description-length", "error", "")
	if !ValidateRepoLayout(root, ValidateOptions{SkipDescriptionGate: true}).Valid {
		t.Fatal("skipping the gate should pass")
	}
}

func TestLegacyScaffold(t *testing.T) {
	root := t.TempDir()
	result := scaffold(t, root, ScaffoldOptions{Name: "widget-tool", Description: scrape})
	if len(result.Written) != 2 || exists(filepath.Join(root, ".claude-plugin")) {
		t.Fatalf("written = %v", result.Written)
	}
}
