package plugin

// Antigravity's own formats (antigravity.google/docs/build-plugins): a root
// hooks.json of named groups, and agents/*.md. Neither agents/*.md nor the
// group format is part of agent-plugins. Both are optional.

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

// validateRootHooks checks a root hooks.json. One that declares an
// agent-plugins $schema is read as that format instead.
func validateRootHooks(pluginRoot string) []Finding {
	c := newHookCheck()
	path := filepath.Join(pluginRoot, "hooks.json")
	if !exists(path) {
		return c.findings
	}
	var document any
	data, err := os.ReadFile(path)
	if err == nil {
		document, err = decodeOrdered(data)
	}
	if err != nil {
		c.add("antigravity-hooks", "error", "Antigravity hooks.json is not valid JSON", err.Error(), "fix the JSON syntax error")
		return c.findings
	}
	c.scanSecrets(string(data), "hooks.json")
	c.walkSecretKeys(document, "hooks.json")
	if declaresAgentPlugins(document) {
		c.portable(document, "hooks.json")
		c.verifyScripts(pluginRoot)
		return c.findings
	}
	groups, ok := document.(*object)
	if !ok {
		c.structure("Antigravity hooks.json must be an object of named groups", "hooks.json")
		return c.findings
	}
	for _, name := range groups.keys {
		group, ok := groups.vals[name].(*object)
		if !ok {
			c.structure("Antigravity hook group must be an object", "hooks.json: "+name)
			continue
		}
		if _, isBool := group.value("enabled").(bool); !isBool {
			c.structure("Antigravity hook group needs a boolean enabled", "hooks.json: "+name+".enabled")
		}
		for _, event := range group.keys {
			if event == "enabled" {
				continue
			}
			c.antigravityEvent(name+"."+event, event, group.vals[event])
		}
	}
	c.verifyScripts(pluginRoot)
	return c.findings
}

func (c *hookCheck) structure(claim, evidence string) {
	c.add("antigravity-hooks", "error", claim, evidence, "follow the hooks.json format at antigravity.google/docs/build-plugins")
}

func (c *hookCheck) antigravityEvent(where, event string, value any) {
	entries, ok := value.([]any)
	if !ok {
		c.structure("Antigravity hook event must be an array", "hooks.json: "+where)
		return
	}
	wrapped := event == "PreToolUse" || event == "PostToolUse"
	for i, entry := range entries {
		at := fmt.Sprintf("%s[%d]", where, i)
		if !wrapped {
			c.antigravityHandler(at, entry)
			continue
		}
		wrapper, _ := entry.(*object)
		handlers, _ := wrapper.value("hooks").([]any)
		if len(handlers) == 0 {
			c.structure("Antigravity tool-use entry needs a non-empty hooks array", "hooks.json: "+at)
			continue
		}
		if matcher, present := wrapper.get("matcher"); present {
			if _, isString := matcher.(string); !isString {
				c.structure("Antigravity matcher must be a string", "hooks.json: "+at+".matcher")
			}
		}
		for j, handler := range handlers {
			c.antigravityHandler(fmt.Sprintf("%s.hooks[%d]", at, j), handler)
		}
	}
}

func (c *hookCheck) antigravityHandler(at string, value any) {
	handler, ok := value.(*object)
	if !ok || len(handler.keys) == 0 {
		c.structure("Antigravity hook handler must be a non-empty object", "hooks.json: "+at)
		return
	}
	if _, present := handler.get("hooks"); present {
		c.structure("only PreToolUse and PostToolUse wrap handlers in hooks", "hooks.json: "+at)
		return
	}
	for _, field := range []string{"command", "commandWindows"} {
		if raw, present := handler.get(field); present {
			if command, isString := raw.(string); !isString || jsTrim(command) == "" {
				c.structure("Antigravity hook command must be a non-empty string", "hooks.json: "+at+"."+field)
			}
		}
	}
	c.plainCommand(at, handler)
}

// validateAgents checks the frontmatter of every agents/*.md.
func validateAgents(pluginRoot string) []Finding {
	findings := []Finding{}
	add := func(claim, evidence string) {
		findings = append(findings, newFinding("antigravity-agents", "error", claim, evidence, "start the file with a --- block containing name: and description:"))
	}
	entries, err := os.ReadDir(filepath.Join(pluginRoot, "agents"))
	if err != nil {
		if !os.IsNotExist(err) {
			add("Antigravity agents directory cannot be read", err.Error())
		}
		return findings
	}
	for _, entry := range entries {
		if !strings.HasSuffix(entry.Name(), ".md") {
			continue
		}
		label := "agents/" + entry.Name()
		data, err := os.ReadFile(filepath.Join(pluginRoot, "agents", entry.Name()))
		if err != nil {
			add("Antigravity agent file cannot be read", label+": "+err.Error())
			continue
		}
		parsed := ParseSkillFrontmatter(string(data))
		if !parsed.OK {
			add("Antigravity agent has no readable frontmatter", label+": "+parsed.Reason)
			continue
		}
		for _, field := range []string{"name", "description"} {
			raw := parsed.Raw[field]
			text, _, _ := unquote(raw.Value)
			if jsTrim(text) == "" && !raw.Multiline {
				add("Antigravity agent frontmatter has no "+field, label)
			}
		}
	}
	return findings
}
