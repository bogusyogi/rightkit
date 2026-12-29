package plugininstall

import (
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"path"
	"path/filepath"
	"slices"
	"sort"
	"strings"

	"golang.org/x/mod/semver"
)

// codexForwarders is the number of earlier releases an open Codex session may
// have started on and still find its hook program.
const codexForwarders = 5

// forwardOpenCodexSessions keeps the hook program of the earlier plugin folders.
// Codex keeps its copy in a folder named by the version and deletes the others
// when it installs, and an open session goes on calling the folder it started
// with. The launcher finds the installed release by itself. Codex loads the
// highest version folder, so none above the installed release is made: after a
// rollback an open session needs a restart.
func forwardOpenCodexSessions(spec HostSpec, env HostEnv, before []string) error {
	source := env.SourceVersion()
	var earlier []string
	for _, version := range before {
		if semver.IsValid("v"+version) && semver.IsValid("v"+source) && semver.Compare("v"+version, "v"+source) < 0 {
			earlier = append(earlier, version)
		}
	}
	sort.Slice(earlier, func(i, j int) bool {
		return semver.Compare("v"+earlier[i], "v"+earlier[j]) > 0
	})
	if len(earlier) > codexForwarders {
		earlier = earlier[:codexForwarders]
	}
	cache := env.ConfigPath(spec.Probe.Directory)
	for _, version := range earlier {
		dir := filepath.Join(cache, version)
		if _, err := os.Stat(dir); err == nil {
			continue
		}
		for _, rel := range env.Product.CodexKeep {
			raw, err := os.ReadFile(filepath.Join(env.pluginDir(), filepath.FromSlash(rel)))
			if os.IsNotExist(err) {
				continue
			}
			if err != nil {
				return err
			}
			file := filepath.Join(dir, filepath.FromSlash(rel))
			if err := os.MkdirAll(filepath.Dir(file), 0o755); err != nil {
				return err
			}
			if err := os.WriteFile(file, raw, 0o755); err != nil {
				return err
			}
		}
	}
	return nil
}

// Approval is whether Codex runs the plugin's hooks. It runs them only after the
// user has approved each one, and only the user can.
type Approval string

const (
	ApprovalPending Approval = "pending"
	ApprovalGiven   Approval = "approved"
)

func (a Approval) notice(p Product) string {
	if a != ApprovalPending {
		return ""
	}
	return "Codex does not run the hooks of " + p.DisplayName + " yet: open Codex, type /hooks and approve the ones from " + p.ID
}

// codexApproval reads the approvals Codex has recorded, one for each hook under
// <plugin>:<file>:<event>:<group>:<hook>. A hook the user switched off is settled
// too. A hook that changed since its approval is not noticed here: Codex compares
// a hash of its own making.
func codexApproval(spec HostSpec, env HostEnv, config string) Approval {
	keys, err := codexHookKeys(env.pluginDir(), spec.Probe.Key)
	if err != nil {
		return ApprovalPending // hooks that cannot be listed are not known to be approved
	}
	if len(keys) == 0 {
		return ""
	}
	for _, key := range keys {
		state, _ := tomlTableScan(config, "hooks.state", key)
		if state["trusted_hash"] == "" && state["enabled"] != "false" {
			return ApprovalPending
		}
	}
	return ApprovalGiven
}

// askCodexTrustAgain marks the hooks as not approved after Codex took its copy of
// the plugin again. Codex then holds them back until the user trusts them again,
// and leaves the approvals it has recorded as they were, so codexApproval cannot
// see it (bogusyogi/prana#1050).
func askCodexTrustAgain(steps []HostStep, hosts []HostStatus, product Product) {
	for i := range hosts {
		h := &hosts[i]
		added := slices.ContainsFunc(steps, func(s HostStep) bool {
			return s.Host == h.ID && s.Status == "ok" && len(s.Argv) > 2 && slices.Equal(s.Argv[1:3], []string{"plugin", "add"})
		})
		if added && h.Approval == ApprovalGiven {
			h.Approval = ApprovalPending
			h.Notice = h.Approval.notice(product)
		}
	}
}

func codexHookKeys(plugin, key string) ([]string, error) {
	raw, err := os.ReadFile(filepath.Join(plugin, ".codex-plugin", "plugin.json"))
	if err != nil {
		return nil, err
	}
	var manifest struct {
		Hooks json.RawMessage `json:"hooks"`
	}
	if err := json.Unmarshal(raw, &manifest); err != nil {
		return nil, err
	}
	var files []string
	if len(manifest.Hooks) == 0 || string(manifest.Hooks) == "null" {
		if _, err := os.Stat(hostPath(plugin, "hooks/hooks.json")); os.IsNotExist(err) {
			return nil, nil
		}
		files = []string{"hooks/hooks.json"}
	} else if json.Unmarshal(manifest.Hooks, &files) != nil {
		var file string
		if err := json.Unmarshal(manifest.Hooks, &file); err != nil {
			return nil, fmt.Errorf("the plugin names its hooks in a form this module does not read")
		}
		files = []string{file}
	}
	var keys []string
	for _, file := range files {
		more, err := codexFileKeys(plugin, path.Clean(file), key)
		if err != nil {
			return nil, err
		}
		keys = append(keys, more...)
	}
	sort.Strings(keys)
	return keys, nil
}

func codexFileKeys(plugin, file, key string) ([]string, error) {
	raw, err := os.ReadFile(hostPath(plugin, file))
	if err != nil {
		return nil, err
	}
	var doc struct {
		Hooks map[string][]struct {
			Hooks []json.RawMessage `json:"hooks"`
		} `json:"hooks"`
	}
	if err := json.Unmarshal(raw, &doc); err != nil {
		return nil, err
	}
	var keys []string
	for event, groups := range doc.Hooks {
		for i, group := range groups {
			for j := range group.Hooks {
				keys = append(keys, fmt.Sprintf("%s:%s:%s:%d:%d", key, file, codexEventName(event), i, j))
			}
		}
	}
	return keys, nil
}

func codexEventName(event string) string {
	var name strings.Builder
	for i, r := range event {
		if r >= 'A' && r <= 'Z' {
			if i > 0 {
				name.WriteByte('_')
			}
			r += 'a' - 'A'
		}
		name.WriteRune(r)
	}
	return name.String()
}

// deadCodexHook matches a command that starts a program in the payload folder the
// product no longer keeps programs in.
func deadCodexHook(env HostEnv) func(string) bool {
	if env.Current == "" || env.Product.DeadCodexHooks == "" {
		return func(string) bool { return false }
	}
	old := strings.ToLower(filepath.ToSlash(env.Current) + "/" + env.Product.DeadCodexHooks + "/")
	return func(command string) bool { return strings.Contains(command, old) }
}

// hooksBehind says which events keep a hook that cannot go without moving the one
// of another program.
func hooksBehind(events []string) string {
	return fmt.Sprintf("take the old hooks of %s out by hand: each has the hook of another program behind it in one group, and Codex keeps approvals by position", strings.Join(events, ", "))
}

// withoutHooks takes the matching commands out of a hook file. match is given each
// command in lower case with forward slashes. Codex keeps its approvals by
// position (event:group:hook), so with keepPlaces a group left empty stays: without
// it the hooks of other programs behind it would lose their approval. Measured
// with hooks/list. A command with another program's hook behind it in its own group
// cannot go without moving that one: it stays, and its event is in the third result.
func withoutHooks(raw []byte, match func(string) bool, keepPlaces bool) ([]byte, int, []string, error) {
	taken := 0
	var behind []string
	if len(bytes.TrimSpace(raw)) == 0 {
		return raw, 0, nil, nil
	}
	root, err := hostParseObject(raw)
	if err != nil {
		return nil, 0, nil, err
	}
	for i := range root {
		if root[i].key != "hooks" || string(root[i].value) == "null" {
			continue
		}
		events, err := hostParseObject(root[i].value)
		if err != nil {
			return nil, 0, nil, err
		}
		var keptEvents []hostMember
		for _, event := range events {
			var groups, keptGroups []json.RawMessage
			if err := json.Unmarshal(event.value, &groups); err != nil {
				return nil, 0, nil, err
			}
			for _, raw := range groups {
				group, err := hostParseObject(raw)
				if err != nil {
					return nil, 0, nil, err
				}
				emptied := false
				for m := range group {
					if group[m].key != "hooks" {
						continue
					}
					var hooks, kept []json.RawMessage
					if err := json.Unmarshal(group[m].value, &hooks); err != nil {
						return nil, 0, nil, err
					}
					last := -1 // the last hook of another program
					for n, hook := range hooks {
						if !hookMatches(hook, match) {
							last = n
						}
					}
					for n, hook := range hooks {
						if hookMatches(hook, match) {
							if !keepPlaces || n > last {
								continue
							}
							if !slices.Contains(behind, event.key) {
								behind = append(behind, event.key)
							}
						}
						kept = append(kept, hook)
					}
					taken += len(hooks) - len(kept)
					emptied = len(hooks) > 0 && len(kept) == 0
					group[m].value = codexArray(kept)
				}
				if !emptied || keepPlaces {
					keptGroups = append(keptGroups, hostEncodeObject(group))
				}
			}
			if len(keptGroups) == 0 && len(groups) > 0 {
				continue
			}
			event.value = codexArray(keptGroups)
			keptEvents = append(keptEvents, event)
		}
		root[i].value = hostEncodeObject(keptEvents)
	}
	next, err := hostIndentJSON(hostEncodeObject(root))
	return next, taken, behind, err
}

// hookMatches tries the shell form, the form with separate arguments and the
// command Codex has for Windows.
func hookMatches(raw json.RawMessage, match func(string) bool) bool {
	var hook map[string]json.RawMessage
	if json.Unmarshal(raw, &hook) != nil {
		return false
	}
	var shell, windows string
	var args []string
	_ = json.Unmarshal(hook["command"], &shell)
	_ = json.Unmarshal(hook["args"], &args)
	_ = json.Unmarshal(hook["commandWindows"], &windows)
	for _, command := range []string{shell, strings.Join(append([]string{shell}, args...), " "), windows} {
		if command != "" && match(strings.ToLower(strings.ReplaceAll(command, `\`, "/"))) {
			return true
		}
	}
	return false
}

func codexArray(items []json.RawMessage) json.RawMessage {
	return append(append(json.RawMessage("["), bytes.Join(rawSlices(items), []byte(","))...), ']')
}

func rawSlices(items []json.RawMessage) [][]byte {
	out := make([][]byte, len(items))
	for i, item := range items {
		out[i] = item
	}
	return out
}
