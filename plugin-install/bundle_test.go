package plugininstall

import (
	"bytes"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestAssembleBundleUniversalLayoutForPranaAndLegion(t *testing.T) {
	src := t.TempDir()
	write := func(rel, body string) {
		t.Helper()
		p := filepath.Join(src, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(p, []byte(body), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	write(".claude-plugin/plugin.json", `{"name":"pulse","version":"0.2.37","description":"Pulse"}`)
	write(".codex-plugin/plugin.json", `{"name":"pulse","version":"0.2.37","skills":"./skills/","hooks":"./hooks/codex.json"}`)
	write(".antigravity-plugin/plugin.json", `{"name":"pulse","version":"0.2.37","description":"Pulse","keywords":["pulse"],"license":"MIT"}`)
	write(".claude-plugin/marketplace.json", `{"name":"pulse","plugins":[{"name":"pulse","source":"./"}]}`)
	write(".agents/plugins/marketplace.json", `{"name":"pulse","plugins":[{"name":"pulse","source":{"source":"local","path":"./"}}]}`)
	write("hooks.json", `{"pulse":{"enabled":true}}`)
	write("hooks/hooks.json", `{"hooks":{}}`)
	write("hooks/codex.json", `{"hooks":{}}`)
	write("skills/chat/SKILL.md", "---\nname: chat\ndescription: Chat.\n---\n")
	write("skills/chat/research-sources/notes.md", "notes")
	write("adapters/claude/agents/oracle.md", "---\nname: oracle\ndescription: \"Reviewer.\"\ntools: Read, Grep\nmodel: opus\n---\nReview.\n")
	write("logo.svg", "<svg/>")
	write("rules.md", "# Rules\n")

	specRaw := `{
  "schemaVersion": 1,
  "kind": "right-plugin-bundle",
  "id": "pulse",
  "version": "0.2.37",
  "description": "Prana agent plugin",
  "author": {"name": "Orthic Labs"},
  "license": "Proprietary",
  "homepage": "https://orthiclabs.com",
  "repository": "https://github.com/bogusyogi/prana",
  "keywords": ["prana", "pulse"],
  "copy": [
    {"from": ".claude-plugin/plugin.json", "to": ".claude-plugin/plugin.json"},
    {"from": ".codex-plugin/plugin.json", "to": ".codex-plugin/plugin.json"},
    {"from": ".antigravity-plugin/plugin.json", "to": ".antigravity-plugin/plugin.json"},
    {"from": "hooks/codex.json", "to": "hooks/codex.json"},
    {"from": "skills", "to": "skills"},
    {"from": "adapters/claude/agents", "to": "adapters/claude/agents"}
  ],
  "rules": {"from": "rules.md", "to": "rules/AGENTS.md"},
  "logo": {"from": "logo.svg", "to": "assets/logo.svg"},
  "hooks": {"antigravity": "hooks.json", "claude": "hooks/hooks.json", "codex": "hooks/codex.json"},
  "antigravityAgents": {"sourceDir": "adapters/claude/agents"},
  "antigravity": {"displayName": "Prana", "logo": "assets/logo.svg", "suggestedPrompts": ["Check my inbox"]},
  "marketplaces": {"claudeFrom": ".claude-plugin/marketplace.json", "codexFrom": ".agents/plugins/marketplace.json", "description": "Prana"}
}`
	specPath := filepath.Join(src, "bundle.json")
	if err := os.WriteFile(specPath, []byte(specRaw), 0o644); err != nil {
		t.Fatal(err)
	}
	out := filepath.Join(t.TempDir(), "dist")
	var stdout, stderr bytes.Buffer
	code := runAssembleCLI([]string{"--spec", specPath, "--source", src, "--out", out}, &stdout, &stderr)
	if code != ExitOK {
		t.Fatalf("code=%d stderr=%s", code, stderr.String())
	}
	for _, rel := range []string{
		"plugin/plugin.json",
		"plugin/hooks.json",
		"plugin/hooks/claude-hooks.json",
		"plugin/agents/oracle.md",
		"plugin/rules/AGENTS.md",
		"plugin/assets/logo.svg",
		".claude-plugin/marketplace.json",
		".agents/plugins/marketplace.json",
	} {
		if _, err := os.Stat(filepath.Join(out, filepath.FromSlash(rel))); err != nil {
			t.Errorf("missing %s", rel)
		}
	}
	if _, err := os.Stat(filepath.Join(out, "plugin", "skills", "chat", "research-sources")); err == nil {
		t.Error("research-sources directory must be excluded from assembled plugin")
	}
	if _, err := os.Stat(filepath.Join(out, "plugin", "hooks", "hooks.json")); err == nil {
		t.Error("claude hooks must not sit at hooks/hooks.json")
	}
	var claude map[string]any
	rawClaude, _ := os.ReadFile(filepath.Join(out, "plugin", ".claude-plugin", "plugin.json"))
	_ = json.Unmarshal(rawClaude, &claude)
	if claude["hooks"] != "./hooks/claude-hooks.json" {
		t.Fatalf("claude hooks = %v", claude["hooks"])
	}
	var agy map[string]any
	rawAgy, _ := os.ReadFile(filepath.Join(out, "plugin", ".antigravity-plugin", "plugin.json"))
	_ = json.Unmarshal(rawAgy, &agy)
	if agy["displayName"] != "Prana" || agy["keywords"] != nil {
		t.Fatalf("agy = %+v", agy)
	}
	agentRaw, _ := os.ReadFile(filepath.Join(out, "plugin", "agents", "oracle.md"))
	if !strings.Contains(string(agentRaw), "model: pro\nenableWriteTools: false\n") {
		t.Fatalf("agent = %s", agentRaw)
	}
}

// A link in the source folder never puts a file from outside it into the bundle.
func TestAssembleBundleRefusesLinksOutOfTheSource(t *testing.T) {
	for name, one := range map[string]struct {
		link   string
		toFile bool
		change func(*BundleSpec)
	}{
		"copied file":   {"a", true, func(s *BundleSpec) { s.Copy = []BundleCopy{{From: "a", To: "a"}} }},
		"copied folder": {"a", false, func(s *BundleSpec) { s.Copy = []BundleCopy{{From: "a", To: "a"}} }},
		"parent":        {"a", false, func(s *BundleSpec) { s.Copy = []BundleCopy{{From: "a/secret", To: "a"}} }},
		"nested":        {"own/a", true, func(s *BundleSpec) { s.Copy = []BundleCopy{{From: "own", To: "own"}} }},
		"rules":         {"a", true, func(s *BundleSpec) { s.Rules = &BundleFile{From: "a", To: "a"} }},
		"logo":          {"a", true, func(s *BundleSpec) { s.Logo = &BundleFile{From: "a", To: "a"} }},
		"readme":        {"a", true, func(s *BundleSpec) { s.Readme = &BundleFile{From: "a", To: "a"} }},
		"hooks":         {"a", true, func(s *BundleSpec) { s.Hooks.Claude = "a" }},
		"marketplace":   {"a", true, func(s *BundleSpec) { s.Marketplaces = &BundleMarketplace{ClaudeFrom: "a"} }},
	} {
		t.Run(name, func(t *testing.T) {
			outside, src, out := t.TempDir(), t.TempDir(), t.TempDir()
			secret := filepath.Join(outside, "secret")
			if err := errors.Join(os.WriteFile(secret, []byte(`{"plugins":[{"name":"x"}],"k":"theirs"}`), 0o644), os.Mkdir(filepath.Join(src, "own"), 0o755)); err != nil {
				t.Fatal(err)
			}
			target := outside
			if one.toFile {
				target = secret
			}
			if err := os.Symlink(target, filepath.Join(src, filepath.FromSlash(one.link))); err != nil {
				t.Skip("this system makes no links:", err)
			}
			spec := BundleSpec{ID: "x", PluginFolder: "plugin"}
			one.change(&spec)
			if _, err := AssembleBundle(spec, AssembleBundleOptions{SourceDir: src, OutDir: out, Version: "1.0.0"}); err == nil {
				t.Error("was accepted")
			}
			_ = filepath.WalkDir(out, func(p string, d os.DirEntry, err error) error {
				if err == nil && !d.IsDir() {
					if body, _ := os.ReadFile(p); strings.Contains(string(body), "theirs") {
						t.Errorf("%s holds a file from outside the source", p)
					}
				}
				return nil
			})
		})
	}
}
