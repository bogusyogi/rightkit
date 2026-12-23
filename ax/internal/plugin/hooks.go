package plugin

// Optional hooks for a plugin. Only tools that push into a chat (Pulse, Legion)
// justify hooks; every other tool ships a skill alone.
//
// Two formats are read from hooks/hooks.json:
//   - host (Claude/Codex): { "hooks": { "<Event>": [ { "matcher"?, "hooks": [
//     { "type": "command", "command", "timeout"?, "commandWindows"? } ] } ] } }
//   - agent-plugins: declares an agent-plugins.org $schema and holds flat
//     { "command", "args"? } handlers. The pinned schema judges its structure.
// The two shapes exclude each other, so the declared $schema picks one.
//
// Both get the same checks on what runs: scripts named under a plugin-root
// placeholder exist inside the root, no command embeds an absolute machine
// path, and nothing carries secret-shaped text or a user-home path.

import (
	"bytes"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"

	"github.com/bogusyogi/rightkit/ax/internal/pathsafe"
	"github.com/bogusyogi/rightkit/ax/internal/redact"
)

// HooksFile is the plugin-relative hooks path.
const HooksFile = "hooks/hooks.json"

// KnownHookEvents are the event names reported without an info finding.
var KnownHookEvents = []string{
	"SessionStart", "SessionEnd", "UserPromptSubmit", "PreToolUse", "PostToolUse", "PostToolUseFailure",
	"Stop", "SubagentStart", "SubagentStop", "Notification", "PreCompact", "PermissionRequest",
}

// DefaultPushEvents are the events a scaffolded hook listens to.
var DefaultPushEvents = []string{"UserPromptSubmit", "PostToolUse", "Stop"}

var (
	rootRef = regexp.MustCompile(`\$\{(?:CLAUDE_PLUGIN_ROOT|PLUGIN_ROOT)\}([\\/][^` + jsSpaceClass + "\"'`" + `;|&)]+)`)
	rootVar = regexp.MustCompile(`\$\{(?:CLAUDE_PLUGIN_ROOT|PLUGIN_ROOT)\}`)
	// A machine-specific absolute path: user-home directories, mounted volumes,
	// or drive-letter paths. System install locations (/Applications, /usr/bin)
	// are legitimate probe targets for a shim and are only flagged in commands.
	userHomePath = regexp.MustCompile(`(?:/Users/[^/` + jsSpaceClass + `"']+|/home/[^/` + jsSpaceClass + `"']+|/Volumes/[^/` + jsSpaceClass + `"']+|[A-Za-z]:[\\/]+Users[\\/]+[^\\/` + jsSpaceClass + `"']+)`)
	secretKey    = regexp.MustCompile(`(?i)^(?:password|passwd|secret|secrets|token|api[_-]?key|access[_-]?key|private[_-]?key|credential|credentials)$`)
	envValue     = regexp.MustCompile(`^\$\{?[A-Za-z_]`)
)

func pathRun(text []rune) int {
	n := 0
	for n < len(text) && !isJSSpace(text[n]) && text[n] != '"' && text[n] != '\'' {
		n++
	}
	return n
}

// absoluteAt returns the absolute path starting text, or "".
func absoluteAt(text []rune) string {
	if len(text) >= 1 && text[0] == '/' {
		if strings.HasPrefix(string(text[1:]), "dev/null") {
			return ""
		}
		if n := pathRun(text[1:]); n > 0 {
			return string(text[:1+n])
		}
		return ""
	}
	if len(text) >= 3 && ((text[0] >= 'A' && text[0] <= 'Z') || (text[0] >= 'a' && text[0] <= 'z')) && text[1] == ':' && (text[2] == '\\' || text[2] == '/') {
		return string(text[:3+pathRun(text[3:])])
	}
	if len(text) >= 2 && text[0] == '\\' && text[1] == '\\' {
		if n := pathRun(text[2:]); n > 0 {
			return string(text[:2+n])
		}
	}
	return ""
}

// absoluteInCommand returns the first absolute path that starts the command or
// follows a space, quote, "=" or "(". "/dev/null" is allowed. It is written out
// because RE2 has no lookahead.
func absoluteInCommand(command string) string {
	text := []rune(command)
	for i := range text {
		if i == 0 {
			if found := absoluteAt(text); found != "" {
				return found
			}
		}
		if r := text[i]; isJSSpace(r) || r == '"' || r == '\'' || r == '=' || r == '(' {
			if found := absoluteAt(text[i+1:]); found != "" {
				return found
			}
		}
	}
	return ""
}

type hookCheck struct {
	findings []Finding
	scripts  []string          // relative paths in first-reference order
	location map[string]string // relative path -> first location referencing it
	handlers int
}

func newHookCheck() *hookCheck {
	return &hookCheck{findings: []Finding{}, location: map[string]string{}}
}

func (c *hookCheck) add(ruleID, severity, claim, evidence, remediation string) {
	c.findings = append(c.findings, newFinding(ruleID, severity, claim, evidence, remediation))
}

func (c *hookCheck) script(relative, where string) {
	if _, seen := c.location[relative]; !seen {
		c.location[relative] = where
		c.scripts = append(c.scripts, relative)
	}
}

func (c *hookCheck) scanSecrets(text, label string) {
	if redact.ContainsSecret(text) {
		c.add("hooks-secret", "error", "hook file carries a secret-shaped string", label, "remove the credential; read it from the environment or the product's own store at run time")
	}
}

func (c *hookCheck) walkSecretKeys(value any, location string) {
	switch v := value.(type) {
	case []any:
		for i, item := range v {
			c.walkSecretKeys(item, fmt.Sprintf("%s[%d]", location, i))
		}
	case *object:
		for _, key := range v.keys {
			item := v.vals[key]
			if text, ok := item.(string); ok && secretKey.MatchString(key) && text != "" && !envValue.MatchString(text) {
				c.add("hooks-secret", "error", "hooks.json holds a literal value under a secret-bearing key", location+"."+key, "reference an environment variable instead of a literal")
			}
			c.walkSecretKeys(item, location+"."+key)
		}
	}
}

// commandText checks one command or argument string and records the scripts it
// names under a plugin-root placeholder.
func (c *hookCheck) commandText(where, text string) (hasRootRef, isAbsolute bool) {
	absolute := absoluteInCommand(rootVar.ReplaceAllString(text, "PLUGINROOT"))
	if absolute != "" {
		c.add("hooks-absolute-path", "error", "hook command embeds an absolute machine path", where+": "+absolute, "anchor scripts at ${CLAUDE_PLUGIN_ROOT} (Claude) or ${PLUGIN_ROOT} (agent-plugins), or call a bare PATH binary")
	}
	for _, match := range rootRef.FindAllStringSubmatch(text, -1) {
		c.script(strings.ReplaceAll(strings.TrimLeft(match[1], `\/`), `\`, "/"), where)
		hasRootRef = true
	}
	return hasRootRef, absolute != ""
}

func (c *hookCheck) pathBinary(where, command string) {
	c.add("hooks-path-binary", "info", "hook runs a PATH-resolved program that this check cannot verify is installed", where+": "+firstField(command), "document the install prerequisite and make the program exit 0 silently when the product is absent")
}

var interpreters = wordSet("sh", "bash", "zsh", "python", "python3", "node", "pwsh", "powershell")

// relativeScript records a "./" or "../" script: the program itself, or the
// first non-flag argument of an interpreter.
func (c *hookCheck) relativeScript(where string, tokens []string) bool {
	if len(tokens) == 0 {
		return false
	}
	candidate := strings.Trim(tokens[0], `"'`)
	if interpreters[candidate] {
		candidate = ""
		for _, token := range tokens[1:] {
			if !strings.HasPrefix(token, "-") {
				candidate = strings.Trim(token, `"'`)
				break
			}
		}
	}
	slashed := strings.ReplaceAll(candidate, `\`, "/")
	if !strings.HasPrefix(slashed, "./") && !strings.HasPrefix(slashed, "../") {
		return false
	}
	c.script(strings.TrimPrefix(slashed, "./"), where)
	return true
}

// plainCommand checks an agent-plugins or Antigravity handler: command,
// optional args, and commandWindows.
func (c *hookCheck) plainCommand(at string, handler *object) {
	for _, field := range []string{"command", "commandWindows"} {
		command, ok := handler.str(field)
		if !ok {
			continue
		}
		hasRootRef, isAbsolute := c.commandText(at+"."+field, command)
		tokens := jsFields(command)
		if field == "command" {
			args, _ := handler.value("args").([]any)
			for i, raw := range args {
				arg, ok := raw.(string)
				if !ok {
					continue
				}
				argRef, argAbsolute := c.commandText(fmt.Sprintf("%s.args[%d]", at, i), arg)
				hasRootRef = hasRootRef || argRef
				isAbsolute = isAbsolute || argAbsolute
				tokens = append(tokens, arg)
			}
		}
		relative := c.relativeScript(at+"."+field, tokens)
		if !hasRootRef && !isAbsolute && !relative {
			c.pathBinary(at+"."+field, command)
		}
	}
}

// verifyScripts checks every referenced script.
func (c *hookCheck) verifyScripts(pluginRoot string) {
	for _, relative := range c.scripts {
		location := c.location[relative]
		absolute := filepath.Join(pluginRoot, filepath.FromSlash(relative))
		if slices.Contains(strings.Split(relative, "/"), "..") || pathsafe.ResolvesOutsideRoot(relative, pluginRoot) {
			c.add("hooks-script-containment", "error", "hook script escapes the plugin root", location+" -> "+relative, "keep scripts, and every symlinked directory above them, inside the plugin root")
			continue
		}
		info, err := os.Stat(absolute)
		if err != nil || !info.Mode().IsRegular() {
			c.add("hooks-script-missing", "error", "hook references a script that does not exist in the plugin", location+" -> "+relative, "ship the script under the plugin root or fix the path")
			continue
		}
		if link, err := os.Lstat(absolute); err != nil || link.Size() > 262144 {
			continue
		}
		data, err := os.ReadFile(absolute)
		if err != nil || bytes.IndexByte(data, 0) >= 0 {
			continue
		}
		c.scanSecrets(string(data), relative)
		if home := userHomePath.FindString(string(data)); home != "" {
			c.add("hooks-absolute-path", "error", "hook script embeds a user-specific machine path", relative+": "+home, "resolve locations at run time from PATH or the environment")
		}
	}
}

func declaresAgentPlugins(document any) bool {
	root, _ := document.(*object)
	declared, _ := root.str("$schema")
	return strings.HasPrefix(declared, schemaBase)
}

// portable checks an agent-plugins hooks document.
func (c *hookCheck) portable(document any, label string) {
	pins, err := LoadPinnedSchemas()
	if err != nil {
		c.add("agent-plugins-pins", "error", "pinned schemas cannot be trusted", err.Error(), "restore the vendored schemas")
		return
	}
	c.findings = append(c.findings, checkSchema("hooks-json-schema", label, "hooks.schema.json", document, pins.Hooks)...)
	root, _ := document.(*object)
	events, _ := root.value("hooks").(*object)
	if events == nil {
		return
	}
	for _, event := range events.keys {
		handlers, _ := events.vals[event].([]any)
		for i, raw := range handlers {
			handler, ok := raw.(*object)
			if !ok {
				continue
			}
			c.handlers++
			c.plainCommand(fmt.Sprintf("hooks.%s[%d]", event, i), handler)
		}
	}
	if c.handlers == 0 {
		c.add("hooks-json-schema", "error", label+" declares no handlers", label, "remove the file or add at least one handler")
	}
}

// host checks the Claude/Codex format.
func (c *hookCheck) host(events *object) {
	for _, event := range events.keys {
		if !slices.Contains(KnownHookEvents, event) {
			c.add("hooks-event", "info", "unknown hook event name (reported, not fatal)", HooksFile+": "+event, "check the host's event list; ignore if intentional forward-compat")
		}
		groups, ok := events.vals[event].([]any)
		if !ok {
			c.add("hooks-json-schema", "error", "hooks."+event+" must be an array of matcher groups", HooksFile, "wrap the handlers: [ { \"hooks\": [ ... ] } ]")
			continue
		}
		for groupIndex, rawGroup := range groups {
			where := fmt.Sprintf("hooks.%s[%d]", event, groupIndex)
			group, _ := rawGroup.(*object)
			handlers, _ := group.value("hooks").([]any)
			if len(handlers) == 0 {
				c.add("hooks-json-schema", "error", where+" needs a non-empty hooks array", HooksFile, "list at least one handler")
				continue
			}
			if matcher, present := group.get("matcher"); present {
				if _, isString := matcher.(string); !isString {
					c.add("hooks-json-schema", "error", where+".matcher must be a string", HooksFile, "use a regex string or remove the matcher")
				}
			}
			for handlerIndex, rawHandler := range handlers {
				at := fmt.Sprintf("%s.hooks[%d]", where, handlerIndex)
				c.handlers++
				handler, _ := rawHandler.(*object)
				kind, _ := handler.str("type")
				command, _ := handler.str("command")
				if kind != "command" || jsTrim(command) == "" {
					c.add("hooks-json-schema", "error", at+" must be { type: \"command\", command: <non-empty string> }", HooksFile, "only command hooks are scaffolded and validated here")
					continue
				}
				if timeout, present := handler.get("timeout"); present {
					if seconds, isNumber := timeout.(float64); !isNumber || !(seconds > 0) {
						c.add("hooks-json-schema", "error", at+".timeout must be a positive number of seconds", HooksFile, "set a timeout so a stuck hook cannot hang the chat")
					}
				}
				for _, field := range []string{"command", "commandWindows"} {
					text, ok := handler.str(field)
					if !ok {
						continue
					}
					hasRootRef, isAbsolute := c.commandText(at+"."+field, text)
					if !hasRootRef && !isAbsolute {
						c.pathBinary(at+"."+field, text)
					}
				}
			}
		}
	}
	if c.handlers == 0 {
		c.add("hooks-json-schema", "error", "hooks/hooks.json declares no handlers", HooksFile, "remove the file or add at least one handler")
	}
}

// ValidateHooks checks hooks/hooks.json; an absent file is no finding.
func ValidateHooks(pluginRoot string) []Finding {
	c := newHookCheck()
	hooksPath := filepath.Join(pluginRoot, "hooks", "hooks.json")
	if !exists(hooksPath) {
		return c.findings
	}
	var document any
	data, err := os.ReadFile(hooksPath)
	if err == nil {
		document, err = decodeOrdered(data)
	}
	if err != nil {
		c.add("hooks-json-parse", "error", "hooks/hooks.json is not valid JSON", err.Error(), "fix the JSON syntax error")
		return c.findings
	}
	if declaresAgentPlugins(document) {
		c.scanSecrets(string(data), HooksFile)
		c.walkSecretKeys(document, "hooks.json")
		c.portable(document, HooksFile)
	} else {
		manifest, _ := document.(*object)
		events, _ := manifest.value("hooks").(*object)
		if events == nil {
			c.add("hooks-json-schema", "error", "hooks/hooks.json needs a top-level hooks object keyed by event name", HooksFile, "shape it as { \"hooks\": { \"<Event>\": [ { \"hooks\": [ { \"type\": \"command\", \"command\": ... } ] } ] } }")
			return c.findings
		}
		if description, present := manifest.get("description"); present {
			if _, isString := description.(string); !isString {
				c.add("hooks-json-schema", "error", "hooks.description must be a string", HooksFile, "make it a string or remove it")
			}
		}
		c.scanSecrets(string(data), HooksFile)
		c.walkSecretKeys(manifest, "hooks.json")
		c.host(events)
	}
	c.verifyScripts(pluginRoot)
	return c.findings
}

// HooksBuild is the scaffolded Claude-format hooks file and its shims.
type HooksBuild struct {
	Manifest        []byte // hooks.json text
	ShimName        string
	Script          string
	WindowsShimName string
	WindowsScript   string
}

var (
	bareProgram   = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]*$`)
	unsafeHookArg = regexp.MustCompile("[`$;&|<>\\\\\"']")
)

// BuildHooksFiles builds a hooks.json plus a shim script that stays silent and
// successful when the product is not installed. A nil events slice means
// DefaultPushEvents.
func BuildHooksFiles(cliCommand, hookArgs string, events []string) (HooksBuild, error) {
	bin := firstField(cliCommand)
	if !bareProgram.MatchString(bin) {
		return HooksBuild{}, fmt.Errorf("hooks need a bare program name for --cli, got %s", quoteJSON(cliCommand))
	}
	args := jsTrim(hookArgs)
	if args == "" {
		return HooksBuild{}, fmt.Errorf("hooks need --hook-args, the subcommand the hook runs (for example \"chat claude-hook\")")
	}
	if unsafeHookArg.MatchString(args) {
		return HooksBuild{}, fmt.Errorf("--hook-args must be plain words (no quotes, redirects or shell operators)")
	}
	if events == nil {
		events = DefaultPushEvents
	}
	for _, event := range events {
		if !slices.Contains(KnownHookEvents, event) {
			return HooksBuild{}, fmt.Errorf("unknown hook event: %s", event)
		}
	}
	shim := "run-" + bin + ".sh"
	handler := obj("type", "command", "shell", "bash", "command", `sh "${CLAUDE_PLUGIN_ROOT}/hooks/`+shim+`" `+args, "timeout", 10)
	byEvent := newObject()
	for _, event := range events {
		byEvent.set(event, []any{obj("hooks", []any{handler})})
	}
	manifest := obj("description", bin+": hand waiting messages to this chat.", "hooks", byEvent)
	script := strings.Join([]string{
		"#!/bin/sh",
		"# Run `" + bin + " " + args + "` with the hook's stdin. Silent and successful when " + bin + " is absent,",
		"# so a computer without " + bin + " never sees a hook error.",
		"if ! command -v " + bin + " >/dev/null 2>&1; then",
		"  exit 0",
		"fi",
		"exec " + bin + " " + args,
		"",
	}, "\n")
	// The Windows twin of the shim (rightkit#428): the same contract as a batch
	// launcher, which a Codex hooks file names through commandWindows.
	windowsScript := strings.Join([]string{
		"@echo off",
		"rem Run `" + bin + " " + args + "` with the hook's stdin. Silent and successful when " + bin + " is absent.",
		"where " + bin + " >nul 2>nul",
		"if errorlevel 1 exit /b 0",
		bin + " " + args,
		"exit /b %ERRORLEVEL%",
		"",
	}, "\r\n")
	return HooksBuild{
		Manifest:        []byte(stringify(manifest, true) + "\n"),
		ShimName:        shim,
		Script:          script,
		WindowsShimName: "run-" + bin + ".cmd",
		WindowsScript:   windowsScript,
	}, nil
}
