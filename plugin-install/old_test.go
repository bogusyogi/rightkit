package plugininstall

import (
	"encoding/json"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"testing"
	"time"
)

func (f *hostFixture) codexHooks(hooks string) {
	f.t.Helper()
	writeFixtureFile(f.t, filepath.Join(f.plugin, ".codex-plugin", "plugin.json"), `{"name":"legion","version":"1.0.1","hooks":"./core/hooks/codex.json"}`)
	writeFixtureFile(f.t, filepath.Join(f.plugin, "core", "hooks", "codex.json"), `{"hooks":`+hooks+`}`)
}

func quoted(s string) string {
	raw, _ := json.Marshal(s)
	return string(raw)
}

func (f *hostFixture) operate(op string, only ...string) HostOperation {
	f.t.Helper()
	res, err := RunHostOperation(f.env.Product.Hosts(), f.env, op, HostOperationOptions{Only: only, Confirm: true})
	if err != nil {
		f.t.Fatal(err)
	}
	return res
}

func oldSteps(res HostOperation, status string) int {
	n := 0
	for _, s := range res.Steps {
		if s.Kind == "old" && s.Status == status {
			n++
		}
	}
	return n
}

// oldClaude is a store with the product under an old name at user scope, in a
// project that exists and in one that is gone.
func oldClaude(t *testing.T) (f *hostFixture, project string) {
	t.Helper()
	f = newHostFixture(t, "claude")
	f.env.Product.OldPlugins = []OldPlugin{{Plugin: "legion@right-suite", RemoveMarketplace: true}}
	f.env.Product.OldHooks = []OldHook{{Harness: "claude-code", Suffix: " _hook", Contains: []string{"/legion"}}}
	project = t.TempDir()
	store := filepath.Join(f.home, ".claude", "plugins", "installed_plugins.json")
	market := filepath.Join(f.home, "right-plugins")
	writeFixtureFile(t, filepath.Join(market, ".claude-plugin", "marketplace.json"), `{"name":"right-suite","plugins":[{"name":"legion"},{"name":"cutright"}]}`)
	entries := map[string]any{"scope": "user", "version": "0.2.3"}
	old := []any{entries, map[string]any{"scope": "project", "projectPath": project, "version": "0.2.3"}, map[string]any{"scope": "project", "projectPath": filepath.Join(project, "gone"), "version": "0.2.3"}}
	var current any
	write := func() {
		plugins := map[string]any{"legion@right-suite": old, "cutright@right-suite": []any{entries}}
		if len(old) == 0 {
			delete(plugins, "legion@right-suite")
		}
		markets := map[string]any{"right-suite": map[string]any{"source": map[string]any{"path": market}, "installLocation": market}}
		if current != nil {
			plugins["legion@orthic-labs"] = []any{current}
			markets["orthic-labs"] = map[string]any{"source": map[string]any{"path": f.current}, "installLocation": f.current}
		}
		raw, _ := json.Marshal(map[string]any{"version": 2, "plugins": plugins})
		writeFixtureFile(t, store, string(raw))
		raw, _ = json.Marshal(markets)
		writeFixtureFile(t, filepath.Join(filepath.Dir(store), "known_marketplaces.json"), string(raw))
	}
	write()
	f.runner.effect = func(argv []string) {
		line := strings.Join(argv[1:], " ")
		var onDisk struct{ Plugins map[string][]any }
		raw, _ := os.ReadFile(store)
		_ = json.Unmarshal(raw, &onDisk)
		old = onDisk.Plugins["legion@right-suite"] // as Claude Code does, start from the file
		if strings.HasPrefix(line, "plugin install legion@orthic-labs ") {
			current = map[string]any{"scope": "user", "version": "1.0.1"}
			write()
		}
		if strings.HasPrefix(line, "plugin uninstall legion@right-suite ") {
			scope := argv[slices.Index(argv, "--scope")+1]
			old = slices.DeleteFunc(old, func(e any) bool {
				entry := e.(map[string]any)
				path, _ := entry["projectPath"].(string)
				return entry["scope"] == scope && !strings.HasSuffix(path, "gone")
			})
			write()
		}
	}
	writeFixtureFile(t, filepath.Join(f.home, ".claude", "settings.json"), `{"theme":"dark","hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"\"C:\\Tools\\Legion\\legion.exe\" _hook"}]},{"hooks":[{"type":"command","command":"mine _hook"}]}],"Stop":[{"hooks":[{"type":"command","command":"/opt/legion","args":["_hook"]}]}]}}`)
	return f, project
}

func TestOldClaudePluginGoesInEveryScopeAfterTheNewOneReadsBack(t *testing.T) {
	f, project := oldClaude(t)
	bare := *f
	bare.env.Product = testProduct()
	if st := stateOf(t, "claude-code", &bare); len(st.Old) != 0 {
		t.Fatalf("a product without old entries reports %+v", st.Old)
	}
	res := f.operate(OpInstall, "claude-code")
	if res.Status != "complete" || oldSteps(res, "ok") != 4 || len(res.Hosts[0].Old) != 0 {
		t.Fatalf("%+v", res)
	}
	joined := f.runner.joined()
	installed := slices.Index(joined, "claude plugin install legion@orthic-labs --scope user")
	first := slices.IndexFunc(joined, func(s string) bool { return strings.Contains(s, "right-suite") })
	if installed < 0 || first < installed {
		t.Fatalf("the old plugin was removed before the new one was in: %q", joined)
	}
	inProject := false
	for _, call := range f.runner.full {
		line := strings.Join(call.Argv, " ")
		if strings.Contains(line, "marketplace remove") {
			t.Fatalf("a marketplace with a plugin of another product was removed: %q", joined)
		}
		inProject = inProject || strings.Contains(line, "--scope project") && call.Dir == project
	}
	if !inProject {
		t.Fatalf("the project's registration was not removed from inside the project: %+v", f.runner.full)
	}
	store, _ := os.ReadFile(filepath.Join(f.home, ".claude", "plugins", "installed_plugins.json"))
	if strings.Contains(string(store), "legion@right-suite") || !strings.Contains(string(store), "cutright@right-suite") {
		t.Fatalf("store: %s", store)
	}
	settings, _ := os.ReadFile(filepath.Join(f.home, ".claude", "settings.json"))
	if strings.Contains(strings.ToLower(string(settings)), "legion") || !strings.Contains(string(settings), "mine _hook") || strings.Contains(string(settings), "Stop") || !strings.Contains(string(settings), `"theme": "dark"`) {
		t.Fatalf("settings: %s", settings)
	}
}

func TestOldRegistrationsStayWhenTheNewOneFails(t *testing.T) {
	f, _ := oldClaude(t)
	f.runner.results["plugin install legion@orthic-labs --scope user"] = HostRunResult{ExitCode: 1, Output: "no"}
	res := f.operate(OpInstall, "claude-code")
	if res.Status != "failed" || oldSteps(res, "waiting") != 4 || len(res.Hosts[0].Old) != 4 {
		t.Fatalf("%+v", res)
	}
}

func TestARemovalThatFailsLeavesTheResultRegistered(t *testing.T) {
	f, _ := oldClaude(t)
	f.runner.results["plugin uninstall legion@right-suite --scope user --keep-data"] = HostRunResult{ExitCode: 1, Output: "no"}
	res := f.operate(OpInstall, "claude-code")
	if res.Status != "registered" || res.Hosts[0].State != StateCurrent || len(res.Problems) != 1 || !strings.Contains(res.Problems[0], "legion@right-suite at user scope") {
		t.Fatalf("%+v", res)
	}
}

func TestOldRegistrationsAreOnlyListedWithoutConfirm(t *testing.T) {
	f, _ := oldClaude(t)
	res, err := RunHostOperation(f.env.Product.Hosts(), f.env, OpInstall, HostOperationOptions{Only: []string{"claude-code"}})
	if err != nil || res.Status != "planned" || oldSteps(res, "planned") != 4 || len(f.runner.calls) != 0 {
		t.Fatalf("%v %+v", err, res)
	}
}

func TestAnOldMarketplaceOfItsOwnGoesToo(t *testing.T) {
	f, _ := oldClaude(t)
	f.env.Product.OldPlugins = append(f.env.Product.OldPlugins, OldPlugin{Plugin: "cutright@right-suite"})
	names := []string{}
	for _, old := range stateOldOf(f, "claude-code") {
		names = append(names, old.Kind)
	}
	if !slices.Contains(names, "marketplace") {
		t.Fatalf("a marketplace that holds nothing else is not listed: %v", names)
	}
}

func stateOldOf(f *hostFixture, id string) []OldFinding {
	spec, _ := FindHost(f.env.Product.Hosts(), id)
	return ProbeHost(spec, f.env).Old
}

func TestOldCodexHooksWorkUntilTheNewOnesAreApproved(t *testing.T) {
	f := newHostFixture(t, "codex")
	f.env.Product.OldHooks = []OldHook{{Harness: "codex", Contains: []string{"legion", "chat-hook"}}}
	f.codexHooks(`{"Stop":[{"hooks":[{"type":"command","command":"new"}]}]}`)
	f.codexConfig(f.current, "true")
	f.copyPlugin(filepath.Join(f.home, ".codex", "plugins", "cache", "legion", "legion", "1.0.1"), ".codex-plugin/plugin.json", "core/hooks/codex.json", "hooks.json")
	file := filepath.Join(f.home, ".codex", "hooks.json")
	writeFixtureFile(t, file, `{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"/Apps/Legion/legion chat-hook stop"}]},{"hooks":[{"type":"command","command":"other"}]}]}}`)

	res := f.operate(OpInstall, "codex")
	if res.Status != "complete" || res.Hosts[0].Approval != ApprovalPending || oldSteps(res, "waiting") != 1 {
		t.Fatalf("before approval: %+v", res)
	}
	if raw, _ := os.ReadFile(file); !strings.Contains(string(raw), "legion chat-hook") {
		t.Fatalf("the working hook went before its successor was approved: %s", raw)
	}

	config := filepath.Join(f.home, ".codex", "config.toml")
	raw, _ := os.ReadFile(config)
	writeFixtureFile(t, config, string(raw)+"\n[hooks.state.\"legion@legion:core/hooks/codex.json:stop:0:0\"]\ntrusted_hash = \"sha256:x\"\n")
	res = f.operate(OpInstall, "codex")
	if res.Status != "complete" || res.Hosts[0].Approval != ApprovalGiven || oldSteps(res, "ok") != 1 {
		t.Fatalf("after approval: %+v", res)
	}
	raw, _ = os.ReadFile(file)
	var got struct {
		Hooks map[string][]struct{ Hooks []struct{ Command string } }
	}
	if err := json.Unmarshal(raw, &got); err != nil || len(got.Hooks["Stop"]) != 2 || len(got.Hooks["Stop"][0].Hooks) != 0 || got.Hooks["Stop"][1].Hooks[0].Command != "other" {
		t.Fatalf("the other hook moved, and Codex would ask for its approval again: %v %s", err, raw)
	}
}

func TestAnOldCodexPluginIsFoundBesideOthers(t *testing.T) {
	f := newHostFixture(t, "codex")
	f.env.Product.OldPlugins = []OldPlugin{{Plugin: "legion@right-suite", Harnesses: []string{"codex"}, RemoveMarketplace: true}}
	config := filepath.Join(f.home, ".codex", "config.toml")
	old := "[marketplaces.right-suite]\nsource = '" + filepath.Join(t.TempDir(), "gone") + "'\n\n[plugins.\"legion@right-suite\"]\nenabled = true\n"
	writeFixtureFile(t, config, old)
	if got := stateOldOf(f, "codex"); len(got) != 2 || got[0].Name != "legion@right-suite" || got[1].Kind != "marketplace" {
		t.Fatalf("%+v", got)
	}
	writeFixtureFile(t, config, old+"\n[plugins.\"genright@right-suite\"]\nenabled = true\n")
	if got := stateOldOf(f, "codex"); len(got) != 1 || got[0].Kind != "plugin" {
		t.Fatalf("a marketplace another plugin came from is listed: %+v", got)
	}
}

func TestAMarketplaceNameOfAnotherProductIsNotTaken(t *testing.T) {
	f := newHostFixture(t, "claude")
	other := t.TempDir()
	writeFixtureFile(t, filepath.Join(other, ".claude-plugin", "marketplace.json"), `{"name":"orthic-labs","plugins":[{"name":"pulse"}]}`)
	f.claudeStore(`[]`, other, false)
	res := f.operate(OpInstall, "claude-code")
	if res.Status != "failed" || len(f.runner.calls) != 0 || !strings.Contains(res.Steps[0].Detail, "needs a name of its own") {
		t.Fatalf("%+v", res)
	}
	writeFixtureFile(t, filepath.Join(f.current, ".claude-plugin", "marketplace.json"), `{"name":"other","plugins":[{"name":"legion"}]}`)
	if _, err := RunHostOperation(DefaultHosts(), f.env, OpInstall, HostOperationOptions{Only: []string{"claude-code"}}); err == nil {
		t.Fatal("a payload with another marketplace name was accepted")
	}
}

func TestAProductDescriptionThatReachesTooFarIsRefused(t *testing.T) {
	good := `"id":"pulse","displayName":"Pulse","claudeMarketplace":"pulse","codexMarketplace":"pulse"`
	if _, err := ParseProduct([]byte(`{` + good + `,"harnesses":["claude-code","codex","muse"],"oldPlugins":[{"plugin":"pulse@right-suite"}],"oldHooks":[{"harness":"codex","suffix":"_hook","contains":["/Pulse"]}]}`)); err != nil {
		t.Fatal(err)
	}
	for _, more := range []string{
		`"oldHooks":[{"harness":"codex"}]`, `"oldHooks":[{"harness":"codex","suffix":"_hook"}]`, `"oldHooks":[{"harness":"codex","contains":["gate"]}]`, `"oldHooks":[{"harness":"pi","contains":["pulse"]}]`,
		`"hookLauncher":"hooks/run"`,
		`"oldPlugins":[{"plugin":"pulse"}]`, `"oldPlugins":[{"plugin":"pulse@pulse"}]`, `"oldPlugins":[{"plugin":"x@pulse","removeMarketplace":true}]`,
		`"harnesses":["emacs"]`, `"harnesses":["grok"]`, `"codexKeep":["../../x"]`, `"unknown":1`,
	} {
		if _, err := ParseProduct([]byte(`{` + good + `,` + more + `}`)); err == nil {
			t.Errorf("accepted %s", more)
		}
	}
}

func TestEveryClaudeProfileIsRegistered(t *testing.T) {
	f := newHostFixture(t, "claude")
	second, gone := filepath.Join(f.home, "ClaudeProfiles", "b", ".claude"), filepath.Join(f.home, "gone")
	if err := os.MkdirAll(second, 0o755); err != nil {
		t.Fatal(err)
	}
	f.runner.effect = nil
	got := RunClaudeProfiles(DefaultHosts(), f.env, OpInstall, true, []string{second, gone})
	if len(got) != 2 || got[0].Status != "failed" || got[0].Hosts[0].State != StateAbsent || got[1].Status != "missing" {
		t.Fatalf("%+v", got)
	}
	for _, call := range f.runner.full {
		if !slices.Contains(call.Env, "CLAUDE_CONFIG_DIR="+second) {
			t.Fatalf("%v did not run in the profile", call.Argv)
		}
	}
	if len(f.runner.full) != 2 || f.env.ConfigRoots[".claude"] != "" {
		t.Fatalf("calls %+v, roots %v", f.runner.calls, f.env.ConfigRoots)
	}
}

func TestAHarnessCommandUsesTheFoldersThatAreRead(t *testing.T) {
	t.Setenv("CLAUDE_CONFIG_DIR", "/elsewhere")
	f := newHostFixture(t)
	env := f.env.commandEnviron()
	if !slices.Contains(env, "HOME="+f.home) || !slices.Contains(env, "CODEX_HOME="+filepath.Join(f.home, ".codex")) || slices.ContainsFunc(env, func(kv string) bool { return strings.HasPrefix(kv, "CLAUDE_CONFIG_DIR=") }) {
		t.Fatalf("a command for %s would write to the user's own folders", f.home)
	}
}

func TestFindClaudeProfiles(t *testing.T) {
	home := t.TempDir()
	for _, path := range []string{
		".claude/sessions/", ".claude/backups/old/.claude.json", ".claude/backups/old/projects/",
		"ClaudeProfiles/b/claude-config/.claude.json", "ClaudeProfiles/b/claude-config/projects/",
		"ClaudeProfiles/b-home/.claude/projects/", "ClaudeProfiles/b-home/.claude.json", ".claude-work/.claude.json", ".claude-work/sessions/",
		"Library/x/.claude.json", "Library/x/projects/", ".other/.claude.json", ".other/projects/",
		"repo/.claude/settings.json", "repo/.claude/sessions/", "ClaudeProfiles/b/.claude.json",
	} {
		writeFixtureFile(t, filepath.Join(home, filepath.FromSlash(path+map[bool]string{true: "file"}[strings.HasSuffix(path, "/")])), "{}")
	}
	got := FindClaudeProfiles(home)
	slices.Sort(got)
	want := []string{"", filepath.Join(home, ".claude-work"), filepath.Join(home, "ClaudeProfiles", "b", "claude-config"), filepath.Join(home, "ClaudeProfiles", "b-home", ".claude")}
	slices.Sort(want)
	if !slices.Equal(got, want) {
		t.Fatalf("found %q, want %q", got, want)
	}
}

func TestACodexMarketplaceThatMovedIsRegisteredAgain(t *testing.T) {
	f := newHostFixture(t, "codex")
	f.codexConfig(filepath.Join(f.home, "elsewhere"), "true")
	res := f.operate(OpRefresh, "codex")
	want := []string{"codex plugin marketplace remove legion", "codex plugin marketplace add " + f.current, "codex plugin add legion@legion"}
	if res.Status != "complete" || !slices.Equal(f.runner.joined(), want) {
		t.Fatalf("%s, ran %q", res.Status, f.runner.joined())
	}
}

func TestAnApprovalThatCannotBeCheckedIsPending(t *testing.T) {
	const one = "[hooks.state.\"legion@legion:core/hooks/codex.json:stop:0:0\"]\ntrusted_hash = \"sha256:x\"\n"
	spec, _ := FindHost(DefaultHosts(), "codex")
	f := newHostFixture(t, "codex")
	f.codexHooks(`{not json`)
	if got := codexApproval(spec, f.env, one); got != ApprovalPending {
		t.Errorf("a hook file that cannot be read: %q", got)
	}
	f.codexHooks(`{"Stop":[{"hooks":[{"type":"command","command":"a"}]}]}`)
	writeFixtureFile(t, filepath.Join(f.plugin, "hooks", "hooks.json"), `{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"c"}]}]}}`)
	manifest := filepath.Join(f.plugin, ".codex-plugin", "plugin.json")
	for hooks, want := range map[string]Approval{
		`["./core/hooks/codex.json"]`: ApprovalGiven, `["./core/hooks/codex.json","./more.json"]`: ApprovalPending, `{"Stop":[]}`: ApprovalPending, `null`: ApprovalPending,
	} {
		writeFixtureFile(t, filepath.Join(f.plugin, "more.json"), `{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"b"}]}]}}`)
		writeFixtureFile(t, manifest, `{"name":"legion","version":"1.0.1","hooks":`+hooks+`}`)
		if got := codexApproval(spec, f.env, one); got != want {
			t.Errorf("hooks %s: %q, want %q", hooks, got, want)
		}
	}
}

func TestACodexHookBehindAnOldOneInItsGroupDoesNotMove(t *testing.T) {
	old := func(command string) bool { return strings.Contains(command, "old") }
	const body = `{"hooks":{"Stop":[{"hooks":[{"command":"old1"},{"command":"other"},{"command":"old2","args":7}]}],"PreToolUse":[{"hooks":[{"command":"old3"}]}],"PreCompact":[{"hooks":[{"command":"old4"},{"command":"other"}]}]}}`
	next, n, behind, err := withoutHooks([]byte(body), old, true)
	if err != nil || n != 2 || !slices.Equal(behind, []string{"Stop", "PreCompact"}) {
		t.Fatalf("%d %v %v", n, behind, err)
	}
	for command, stays := range map[string]bool{"old1": true, "old2": false, "old3": false, "old4": true} {
		if strings.Contains(string(next), command) != stays {
			t.Errorf("%s stays: %v, want %v: %s", command, !stays, stays, next)
		}
	}
	if next, n, behind, err := withoutHooks([]byte(body), old, false); err != nil || n != 4 || len(behind) != 0 || strings.Contains(string(next), "old") {
		t.Fatalf("Claude Code has no positions: %d %v %v", n, behind, err)
	}
}

func TestOneOldCodexHookThatMustStayDoesNotKeepTheOthers(t *testing.T) {
	f := newHostFixture(t, "codex")
	f.env.Product.OldHooks = []OldHook{{Harness: "codex", Contains: []string{"/legion-old"}}}
	file := filepath.Join(f.home, ".codex", "hooks.json")
	writeFixtureFile(t, file, `{"hooks":{"Stop":[{"hooks":[{"command":"/legion-old a"},{"command":"other"}]}],"PreCompact":[{"hooks":[{"command":"/legion-old b"}]}]}}`)
	spec, _ := FindHost(DefaultHosts(), "codex")
	for range 2 {
		err := editOld(spec, f.env, OldFinding{Kind: "hooks", File: file}, file)
		if err == nil || !strings.Contains(err.Error(), "old hooks of Stop out by hand") {
			t.Fatalf("%v", err)
		}
	}
	if raw, _ := os.ReadFile(file); !strings.Contains(string(raw), "legion-old a") || strings.Contains(string(raw), "legion-old b") {
		t.Fatalf("%s", raw)
	}
	if backups, _ := filepath.Glob(file + ".*-backup-*"); len(backups) != 1 {
		t.Fatalf("a run with nothing to take out wrote the file: %v", backups)
	}
}

func TestAMarketplaceFromAnAddressStartsWithTheRemedy(t *testing.T) {
	f := newHostFixture(t, "codex")
	f.codexConfig("https://example.com/plugins.git", "true")
	res := f.operate(OpInstall, "codex")
	if res.Status != "failed" || len(f.runner.calls) != 0 || !strings.HasPrefix(res.Steps[0].Detail, "take the marketplace legion out in Codex") {
		t.Fatalf("%+v", res)
	}
}

func TestAHookFileThatCannotBeReadIsNotCalledClean(t *testing.T) {
	f, _ := oldClaude(t)
	f.env.Product.OldPlugins = nil
	settings := filepath.Join(f.home, ".claude", "settings.json")
	const commented = "{\n  // mine\n  \"hooks\": {}\n}"
	writeFixtureFile(t, settings, commented)
	res := f.operate(OpInstall, "claude-code")
	if res.Status != "registered" || len(res.Problems) != 1 || !strings.Contains(res.Problems[0], "cannot be searched") {
		t.Fatalf("%+v", res)
	}
	if raw, _ := os.ReadFile(settings); string(raw) != commented {
		t.Fatalf("the file was changed: %s", raw)
	}
}

func TestAFileWithoutHooksIsCleanAndUninstallIsNotFailedByOneThatCannotBeRead(t *testing.T) {
	f, _ := oldClaude(t)
	f.env.Product.OldPlugins = nil
	settings := filepath.Join(f.home, ".claude", "settings.json")
	for _, body := range []string{"", " \n", `{"hooks":null}`, `{}`} {
		writeFixtureFile(t, settings, body)
		if got := stateOldOf(f, "claude-code"); len(got) != 0 {
			t.Errorf("%q: %+v", body, got)
		}
	}
	writeFixtureFile(t, settings, "{ // mine\n}")
	if res := f.operate(OpUninstall, "claude-code"); res.Status != "complete" || len(res.Problems) != 1 {
		t.Fatalf("%+v", res)
	}
}

func TestADeadCodexHookInFrontOfAnotherIsReportedAndLeft(t *testing.T) {
	f := newHostFixture(t, "codex")
	file := filepath.Join(f.home, ".codex", "hooks.json")
	dead, _ := json.Marshal(`sh "` + f.current + `/core/hooks/gone" codex stop`)
	body := `{"hooks":{"Stop":[{"hooks":[{"type":"command","command":` + string(dead) + `},{"type":"command","command":"other"}]}]}}`
	writeFixtureFile(t, file, body)
	res := f.operate(OpUninstall, "codex")
	if got := res.Hosts[0].Stray; len(got) != 1 || !got[0].Blocked || len(res.Problems) != 1 || res.Status != "complete" {
		t.Fatalf("%+v", res)
	}
	if raw, _ := os.ReadFile(file); string(raw) != body {
		t.Fatalf("the file was changed: %s", raw)
	}
}

func TestOneDeadCodexHookThatMustStayDoesNotKeepTheOthers(t *testing.T) {
	f := newHostFixture(t, "codex")
	file := filepath.Join(f.home, ".codex", "hooks.json")
	dead, _ := json.Marshal(`sh "` + f.current + `/core/hooks/gone" codex x`)
	blocked := `[{"hooks":[{"type":"command","command":` + string(dead) + `},{"type":"command","command":"other"}]}]`
	writeFixtureFile(t, file, `{"hooks":{"Stop":`+blocked+`,"PreCompact":`+blocked+`,"SessionStart":[{"hooks":[{"type":"command","command":`+string(dead)+`}]}]}}`)
	res := f.operate(OpUninstall, "codex")
	if got := res.Hosts[0].Stray; len(got) != 1 || !got[0].Blocked || !strings.Contains(got[0].Detail, "Stop, PreCompact") || len(res.Problems) != 1 || res.Status != "complete" {
		t.Fatalf("%+v", res)
	}
	if raw, _ := os.ReadFile(file); strings.Count(string(raw), "gone") != 2 {
		t.Fatalf("the dead hook of SessionStart stays: %s", raw)
	}
}

func TestOldRegistrationsStayWhileTheNewPluginIsSwitchedOff(t *testing.T) {
	f, _ := oldClaude(t)
	f.operate(OpInstall, "claude-code")
	f.env.Product.OldHooks[0].Contains = []string{"legion-two"}
	writeFixtureFile(t, filepath.Join(f.home, ".claude", "settings.json"), `{"enabledPlugins":{"legion@orthic-labs":false},"hooks":{"Stop":[{"hooks":[{"type":"command","command":"/x/legion-two _hook"}]}]}}`)
	res := f.operate(OpInstall, "claude-code")
	if !res.Hosts[0].Disabled || oldSteps(res, "waiting") != 1 || len(res.Hosts[0].Old) != 1 {
		t.Fatalf("%+v", res)
	}
}

func TestAComputerWithoutCodexStaysWithoutIt(t *testing.T) {
	f := newHostFixture(t)
	f.operate(OpInstall)
	f.operate(OpUninstall)
	if entries, _ := os.ReadDir(f.home); len(entries) != 0 {
		t.Fatalf("made %v in a home that has no harness", entries)
	}
}

func TestAMarketplaceSharedWithOthersIsNeverRemoved(t *testing.T) {
	f := newHostFixture(t, "codex")
	shared := t.TempDir()
	writeFixtureFile(t, filepath.Join(shared, ".agents", "plugins", "marketplace.json"), `{"name":"legion","plugins":[{"name":"legion"},{"name":"genright"}]}`)
	f.codexConfig(shared, "true")
	for _, op := range []string{OpRefresh, OpUninstall} {
		f.operate(op, "codex")
	}
	if got := strings.Join(f.runner.joined(), "|"); got != "codex plugin remove legion@legion" {
		t.Fatalf("ran %q", got)
	}
	f.codexConfig("https://example.com/legion.git", "true")
	f.runner.calls = nil
	if res := f.operate(OpRefresh, "codex"); res.Status != "failed" || len(f.runner.calls) != 0 || !strings.Contains(res.Steps[0].Detail, "https://example.com") {
		t.Fatalf("a marketplace from an address was replaced: %+v", res)
	}
	config := "[marketplaces.right-suite]\nsource_type = \"git\"\nsource = \"https://example.com/x.git\"\n\n[plugins.\"legion@right-suite\"]\nenabled = true\n"
	writeFixtureFile(t, filepath.Join(f.home, ".codex", "config.toml"), config)
	f.env.Product.OldPlugins = []OldPlugin{{Plugin: "legion@right-suite", RemoveMarketplace: true}}
	if got := stateOldOf(f, "codex"); len(got) != 1 || got[0].Kind != "plugin" {
		t.Fatalf("a marketplace from an address is taken for this product's own: %+v", got)
	}
}

func TestTwoRunsDoNotOverlap(t *testing.T) {
	path := filepath.Join(t.TempDir(), "deep", "x.lock")
	release, err := lockWait(path, 0)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := lockWait(path, 150*time.Millisecond); err == nil {
		t.Fatal("a second run got the lock")
	}
	release()
	if release, err = lockWait(path, 0); err != nil {
		t.Fatalf("the lock was not freed: %v", err)
	}
	release()
}

func TestTwoBackupsInOneSecondAreBothKept(t *testing.T) {
	f := newHostFixture(t)
	file := filepath.Join(f.home, "settings.json")
	writeFixtureFile(t, file, "1")
	if err := os.Chmod(file, 0o644); err != nil {
		t.Fatal(err)
	}
	for _, step := range [][2]string{{"1", "2"}, {"2", "3"}} {
		if err := hostWriteWithBackup(file, []byte(step[0]), []byte(step[1]), f.env); err != nil {
			t.Fatal(err)
		}
	}
	if info, _ := os.Stat(file); runtime.GOOS != "windows" && info.Mode().Perm() != 0o644 {
		t.Fatalf("the file's mode became %v", info.Mode())
	}
	if backups, _ := filepath.Glob(file + ".legion-backup-*"); len(backups) != 2 {
		t.Fatalf("backups: %v", backups)
	}
}
