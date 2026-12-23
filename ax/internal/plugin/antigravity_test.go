package plugin

import "testing"

func antigravityRepo(t *testing.T, hooks string) string {
	t.Helper()
	root := basePlugin(t)
	write(t, root, "hooks.json", hooks)
	return root
}

func TestAntigravityHooksValid(t *testing.T) {
	root := antigravityRepo(t, `{"guard":{"enabled":true,"PreToolUse":[{"matcher":"run","hooks":[{"command":"./scripts/check.sh"}]}],"Stop":[{"command":"tool done"}]}}`)
	write(t, root, "scripts/check.sh", "exit 0\n")
	expect(t, validate(root), true, "hooks-path-binary", "info", "tool")
}

func TestAntigravityHooksFailures(t *testing.T) {
	cases := []struct{ name, hooks, rule, evidence string }{
		{"not json", "{", "antigravity-hooks", ""},
		{"not an object", "[]", "antigravity-hooks", "hooks.json"},
		{"group not an object", `{"g":1}`, "antigravity-hooks", "g"},
		{"no enabled", `{"g":{"Stop":[{"command":"tool"}]}}`, "antigravity-hooks", "g.enabled"},
		{"enabled not boolean", `{"g":{"enabled":"yes"}}`, "antigravity-hooks", "g.enabled"},
		{"event not array", `{"g":{"enabled":true,"Stop":{}}}`, "antigravity-hooks", "g.Stop"},
		{"tool entry unwrapped", `{"g":{"enabled":true,"PreToolUse":[{"command":"tool"}]}}`, "antigravity-hooks", "g.PreToolUse[0]"},
		{"matcher not string", `{"g":{"enabled":true,"PostToolUse":[{"matcher":1,"hooks":[{"command":"tool"}]}]}}`, "antigravity-hooks", "matcher"},
		{"flat event wrapped", `{"g":{"enabled":true,"Stop":[{"hooks":[{"command":"tool"}]}]}}`, "antigravity-hooks", "g.Stop[0]"},
		{"handler not object", `{"g":{"enabled":true,"Stop":["tool"]}}`, "antigravity-hooks", "g.Stop[0]"},
		{"empty command", `{"g":{"enabled":true,"Stop":[{"command":" "}]}}`, "antigravity-hooks", "command"},
		{"missing script", `{"g":{"enabled":true,"Stop":[{"command":"sh ./gone.sh"}]}}`, "hooks-script-missing", "gone.sh"},
		{"escaping script", `{"g":{"enabled":true,"Stop":[{"command":"../evil.sh"}]}}`, "hooks-script-containment", "evil.sh"},
		{"absolute path", `{"g":{"enabled":true,"Stop":[{"command":"/Users/someone/tool"}]}}`, "hooks-absolute-path", "/Users/someone/tool"},
		{"secret", `{"g":{"enabled":true,"Stop":[{"command":"tool --token=abcdefghijkl12345"}]}}`, "hooks-secret", "hooks.json"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			expect(t, validate(antigravityRepo(t, c.hooks)), false, c.rule, "error", c.evidence)
		})
	}
}

func TestAntigravityAgents(t *testing.T) {
	root := basePlugin(t)
	write(t, root, "agents/reviewer.md", "---\nname: reviewer\ndescription: Reviews changes\n---\nbody\n")
	result := validate(root)
	if !result.Valid || has(result.Findings, "antigravity-agents", "", "") {
		t.Fatal(describe(result.Findings))
	}
	for _, text := range []string{
		"# no frontmatter\n",
		"---\nname: a\n",
		"---\ndescription: Reviews changes\n---\n",
		"---\nname: a\n---\n",
		"---\nname: \"\"\ndescription: Reviews changes\n---\n",
	} {
		bad := basePlugin(t)
		write(t, bad, "agents/a.md", text)
		expect(t, validate(bad), false, "antigravity-agents", "error", "agents/a.md")
	}
}
