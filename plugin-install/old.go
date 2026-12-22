package plugininstall

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
)

// OldPlugin is an earlier registration of the product as a plugin, in every scope
// that Claude Code records.
type OldPlugin struct {
	Plugin string `json:"plugin"` // name@marketplace
	// Harnesses are claude-code and codex; empty means both.
	Harnesses []string `json:"harnesses,omitempty"`
	// RemoveMarketplace also takes the marketplace out, unless it offers another
	// plugin or another plugin is installed from it.
	RemoveMarketplace bool `json:"removeMarketplace,omitempty"`
}

// OldHook is an earlier registration of the product in a harness's user hook
// file. A command matches when it ends with Suffix and holds every one of
// Contains, in any case and with either slash. One of Contains names the product.
type OldHook struct {
	Harness  string   `json:"harness"`
	Suffix   string   `json:"suffix,omitempty"`
	Contains []string `json:"contains,omitempty"`
}

// OldFinding is one earlier registration that is still there.
type OldFinding struct {
	Kind    string `json:"kind"` // plugin | marketplace | hooks | unreadable
	Name    string `json:"name,omitempty"`
	Scope   string `json:"scope,omitempty"`
	Project string `json:"project,omitempty"`
	File    string `json:"file,omitempty"`
	Count   int    `json:"count,omitempty"`
	Reason  string `json:"reason,omitempty"`
}

// userHookFiles are the files a program can write hooks into without a plugin.
var userHookFiles = map[string]string{"claude-code": ".claude/settings.json", "codex": ".codex/hooks.json"}

var oldName = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]*$`)

func (o OldPlugin) check(p Product) error {
	name, marketplace, _ := strings.Cut(o.Plugin, "@")
	if !oldName.MatchString(name) || !oldName.MatchString(marketplace) {
		return fmt.Errorf("product %s: old plugin %q is not name@marketplace", p.ID, o.Plugin)
	}
	for _, harness := range o.Harnesses {
		if userHookFiles[harness] == "" {
			return fmt.Errorf("product %s: old plugin %s: harness %q is not claude-code or codex", p.ID, o.Plugin, harness)
		}
	}
	if o.on("claude-code") && o.Plugin == p.claudeKey() || o.on("codex") && o.Plugin == p.codexKey() {
		return fmt.Errorf("product %s: old plugin %s is the registration this product makes", p.ID, o.Plugin)
	}
	if o.RemoveMarketplace && (o.on("claude-code") && marketplace == p.ClaudeMarketplace || o.on("codex") && marketplace == p.CodexMarketplace) {
		return fmt.Errorf("product %s: old plugin %s is in the marketplace this product uses", p.ID, o.Plugin)
	}
	return nil
}

func (o OldPlugin) on(harness string) bool {
	return len(o.Harnesses) == 0 || slices.Contains(o.Harnesses, harness)
}

func (o OldHook) check(p Product) error {
	if userHookFiles[o.Harness] == "" {
		return fmt.Errorf("product %s: old hook: harness %q is not claude-code or codex", p.ID, o.Harness)
	}
	if !slices.ContainsFunc(o.Contains, func(part string) bool {
		return len(strings.TrimSpace(part)) >= 4 && strings.Contains(strings.ToLower(part), p.ID)
	}) {
		return fmt.Errorf("product %s: old hook: contains needs a part of four characters or more with %q in it, or the rule would match the hooks of others", p.ID, p.ID)
	}
	return nil
}

func (o OldHook) match(command string) bool {
	plain := func(s string) string { return strings.ToLower(strings.ReplaceAll(s, `\`, "/")) }
	if !strings.HasSuffix(strings.TrimSpace(command), plain(o.Suffix)) {
		return false
	}
	return !slices.ContainsFunc(o.Contains, func(part string) bool { return !strings.Contains(command, plain(part)) })
}

func oldHookMatch(p Product, harness string) func(string) bool {
	return func(command string) bool {
		return slices.ContainsFunc(p.OldHooks, func(o OldHook) bool { return o.Harness == harness && o.match(command) })
	}
}

type registeredPlugin struct{ key, scope, project string }

// registeredPlugins are the plugins a harness has recorded, of any product.
func registeredPlugins(spec HostSpec, env HostEnv) []registeredPlugin {
	raw, err := os.ReadFile(env.ConfigPath(spec.Probe.File))
	if err != nil {
		return nil
	}
	var out []registeredPlugin
	if spec.Probe.Kind == ProbeCodexConfig {
		for _, m := range codexPluginTable.FindAllStringSubmatch(string(raw), -1) {
			out = append(out, registeredPlugin{key: m[1]})
		}
		return out
	}
	var doc struct {
		Plugins map[string][]claudeStoreEntry `json:"plugins"`
	}
	if json.Unmarshal(raw, &doc) != nil {
		return nil
	}
	for key, entries := range doc.Plugins {
		for _, e := range entries {
			out = append(out, registeredPlugin{key: key, scope: e.Scope, project: e.ProjectPath})
		}
	}
	slices.SortFunc(out, func(a, b registeredPlugin) int {
		return strings.Compare(a.key+"\x00"+a.scope+"\x00"+a.project, b.key+"\x00"+b.scope+"\x00"+b.project)
	})
	return out
}

var codexPluginTable = regexp.MustCompile(`(?m)^[ \t]*\[plugins\.["']([^"'\]]+)["']\]`)

// FindOld reports the product's earlier registrations. It never writes.
func FindOld(spec HostSpec, env HostEnv) []OldFinding {
	if userHookFiles[spec.ID] == "" {
		return nil
	}
	var out []OldFinding
	registered := registeredPlugins(spec, env)
	for _, old := range env.Product.OldPlugins {
		if !old.on(spec.ID) {
			continue
		}
		for _, r := range registered {
			if r.key == old.Plugin {
				out = append(out, OldFinding{Kind: "plugin", Name: r.key, Scope: r.scope, Project: r.project})
			}
		}
		_, marketplace, _ := strings.Cut(old.Plugin, "@")
		if old.RemoveMarketplace && !marketplaceShared(spec, env, marketplace, registered) &&
			!slices.ContainsFunc(out, func(f OldFinding) bool { return f.Kind == "marketplace" && f.Name == marketplace }) {
			out = append(out, OldFinding{Kind: "marketplace", Name: marketplace})
		}
	}
	if !slices.ContainsFunc(env.Product.OldHooks, func(o OldHook) bool { return o.Harness == spec.ID }) {
		return out
	}
	file := env.ConfigPath(userHookFiles[spec.ID])
	raw, err := os.ReadFile(file)
	if os.IsNotExist(err) {
		return out
	}
	n := 0
	if err == nil {
		_, n, _, err = withoutHooks(raw, oldHookMatch(env.Product, spec.ID), false)
	}
	if err != nil {
		return append(out, OldFinding{Kind: "unreadable", File: file, Reason: err.Error()})
	}
	if n > 0 {
		out = append(out, OldFinding{Kind: "hooks", File: file, Count: n})
	}
	return out
}

// marketplaceShared is true for a marketplace that is not registered, and for one
// that holds anything but this product's old plugins: removing a marketplace
// uninstalls every plugin that came from it.
func marketplaceShared(spec HostSpec, env HostEnv, name string, registered []registeredPlugin) bool {
	folder := marketplaceFolder(spec, env, name)
	if folder == "" {
		return true
	}
	isOld := func(key string) bool {
		return slices.ContainsFunc(env.Product.OldPlugins, func(o OldPlugin) bool { return o.on(spec.ID) && o.Plugin == key })
	}
	for _, r := range registered {
		if strings.HasSuffix(r.key, "@"+name) && !isOld(r.key) {
			return true
		}
	}
	m, err := readMarketplace(folder, spec.Probe.Kind)
	if err != nil && !filepath.IsAbs(folder) {
		return true // an address: what it offers is not on this computer
	}
	if err != nil {
		_, gone := os.Stat(folder)
		return !os.IsNotExist(gone)
	}
	return slices.ContainsFunc(m.names(), func(plugin string) bool { return !isOld(plugin + "@" + name) })
}

// removeOld takes the earlier registrations out once the new one is in place. For
// Codex that is when the user has approved the new hooks; until then the old ones
// go on working. A removal that fails leaves the new registration as it is and
// makes the result "registered".
func removeOld(specs []HostSpec, env HostEnv, op string, confirm bool, result *HostOperation) {
	var problems []string
	left := false
	for i, spec := range specs {
		st := result.Hosts[i]
		if len(st.Old) == 0 {
			continue
		}
		wait := ""
		switch {
		case op == OpUninstall:
		case st.State != StateCurrent:
			wait = "kept until the new registration reads back"
		case st.Disabled:
			wait = "kept while the new plugin is switched off in " + spec.DisplayName
		case st.Approval == ApprovalPending:
			wait = "kept until the new hooks are approved in Codex; run this again after that"
		}
		for _, old := range st.Old {
			step := oldStep(spec, env, st.Binary, old)
			switch {
			case !confirm:
				step.Detail = strings.TrimPrefix(step.Detail+"; "+wait, "; ")
				step.Detail = strings.TrimSuffix(step.Detail, "; ")
			case wait != "":
				step.Status, step.Detail = "waiting", wait
			default:
				step = applyOldStep(spec, env, old, step)
			}
			result.Steps = append(result.Steps, step)
		}
		if !confirm || wait != "" {
			continue
		}
		result.Hosts[i] = ProbeHost(spec, env)
		for _, old := range result.Hosts[i].Old {
			if old.Kind == "unreadable" {
				problems = append(problems, spec.ID+": "+old.String())
				continue
			}
			left = true
			problems = append(problems, fmt.Sprintf("%s: the earlier registration is still there: %s", spec.ID, old))
		}
	}
	if len(problems) == 0 {
		return
	}
	result.Problems = append(result.Problems, problems...)
	if op == OpUninstall {
		if left {
			result.Status = "failed"
		}
	} else if result.Status == "complete" {
		result.Status = "registered"
	}
}

func (f OldFinding) String() string {
	switch f.Kind {
	case "unreadable":
		return fmt.Sprintf("%s cannot be searched for old hooks: %s", f.File, f.Reason)
	case "hooks":
		return fmt.Sprintf("%d hook(s) in %s", f.Count, f.File)
	case "plugin":
		text := "plugin " + f.Name
		if f.Scope != "" {
			text += " at " + f.Scope + " scope"
		}
		if f.Project != "" {
			text += " for " + f.Project
		}
		return text
	}
	return f.Kind + " " + f.Name
}

func oldStep(spec HostSpec, env HostEnv, binary string, old OldFinding) HostStep {
	step := HostStep{Host: spec.ID, Kind: "old", Status: "planned", Detail: "remove " + old.String()}
	switch {
	case old.Kind == "hooks", old.Kind == "unreadable":
		step.File = old.File
	case old.Kind == "marketplace":
		step.Argv = []string{binary, "plugin", "marketplace", "remove", old.Name}
	case spec.ID == "codex":
		step.Argv = []string{binary, "plugin", "remove", old.Name}
	case old.Project != "" && !hostDirectory(old.Project):
		step.File = env.ConfigPath(spec.Probe.File) // Claude Code uninstalls only from inside the project
	default:
		step.Argv, step.Dir = []string{binary, "plugin", "uninstall", old.Name, "--scope", old.Scope, "--keep-data"}, old.Project
	}
	return step
}

func applyOldStep(spec HostSpec, env HostEnv, old OldFinding, step HostStep) HostStep {
	if step.File != "" {
		step.Status = "ok"
		if err := editOld(spec, env, old, step.File); err != nil {
			step.Status, step.Detail = "failed", err.Error()
		}
		return step
	}
	if step.Argv[0] == "" {
		step.Argv, step.Status, step.Detail = nil, "failed", spec.Binary+" is not on PATH, so its command cannot run"
		return step
	}
	done, _ := applyHostSteps(spec, env, []HostStep{{Host: spec.ID, Kind: "command", Argv: step.Argv, Dir: step.Dir, Detail: step.Detail}})
	done[0].Kind = "old"
	return done[0]
}

func editOld(spec HostSpec, env HostEnv, old OldFinding, file string) error {
	raw, err := os.ReadFile(file)
	if err != nil {
		return err
	}
	var next []byte
	var behind []string
	if old.Kind != "plugin" {
		var taken int
		next, taken, behind, err = withoutHooks(raw, oldHookMatch(env.Product, spec.ID), spec.ID == "codex")
		if err == nil && taken == 0 && len(behind) > 0 {
			return fmt.Errorf("%s: %s", file, hooksBehind(behind))
		}
	} else {
		next, err = dropClaudeEntries(raw, old.Name, func(e claudeStoreEntry) bool { return e.Scope == old.Scope && e.ProjectPath == old.Project })
	}
	if err != nil {
		return fmt.Errorf("%s: %w", file, err)
	}
	if err := hostWriteWithBackup(file, raw, next, env); err != nil || len(behind) == 0 {
		return err
	}
	return fmt.Errorf("%s: %s", file, hooksBehind(behind))
}

func hostDirectory(path string) bool {
	info, err := os.Stat(path)
	return err == nil && info.IsDir()
}
