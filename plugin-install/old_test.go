package plugininstall

import (
	"encoding/json"
	"os"
	"path/filepath"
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
	f.env.Product.OldHooks = []OldHook{{Harness: "claude-code", Suffix: " _hook", Contains: []string{"/gate"}}}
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
	writeFixtureFile(t, filepath.Join(f.home, ".claude", "settings.json"), `{"theme":"dark","hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"\"C:\\Tools\\Gate\\gate.exe\" _hook"}]},{"hooks":[{"type":"command","command":"mine _hook"}]}],"Stop":[{"hooks":[{"type":"command","command":"/opt/gate","args":["_hook"]}]}]}}`)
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
	if strings.Contains(strings.ToLower(string(settings)), "gate") || !strings.Contains(string(settings), "mine _hook") || strings.Contains(string(settings), "Stop") || !strings.Contains(string(settings), `"theme": "dark"`) {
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
	f.env.Product.OldHooks = []OldHook{{Harness: "codex", Contains: []string{"pulse", "chat-hook"}}}
	f.codexHooks(`{"Stop":[{"hooks":[{"type":"command","command":"new"}]}]}`)
	f.codexConfig(f.current, "true")
	f.copyPlugin(filepath.Join(f.home, ".codex", "plugins", "cache", "legion", "legion", "1.0.1"), ".codex-plugin/plugin.json", "core/hooks/codex.json", "hooks.json")
	file := filepath.Join(f.home, ".codex", "hooks.json")
	writeFixtureFile(t, file, `{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"/Apps/Pulse/pulse chat-hook stop"}]},{"hooks":[{"type":"command","command":"other"}]}]}}`)

	res := f.operate(OpInstall, "codex")
	if res.Status != "complete" || res.Hosts[0].Approval != ApprovalPending || oldSteps(res, "waiting") != 1 {
		t.Fatalf("before approval: %+v", res)
	}
	if raw, _ := os.ReadFile(file); !strings.Contains(string(raw), "pulse chat-hook") {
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
	const old = "[marketplaces.right-suite]\nsource = '/gone'\n\n[plugins.\"legion@right-suite\"]\nenabled = true\n"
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
	if _, err := ParseProduct([]byte(`{` + good + `,"harnesses":["claude-code","codex","muse"],"oldPlugins":[{"plugin":"pulse@right-suite"}],"oldHooks":[{"harness":"codex","suffix":"_hook"}]}`)); err != nil {
		t.Fatal(err)
	}
	for _, more := range []string{
		`"oldHooks":[{"harness":"codex"}]`, `"oldHooks":[{"harness":"codex","contains":[" "]}]`, `"oldHooks":[{"harness":"pi","suffix":"_hook"}]`,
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
	for _, step := range [][2]string{{"1", "2"}, {"2", "3"}} {
		if err := hostWriteWithBackup(file, []byte(step[0]), []byte(step[1]), f.env); err != nil {
			t.Fatal(err)
		}
	}
	if backups, _ := filepath.Glob(file + ".legion-backup-*"); len(backups) != 2 {
		t.Fatalf("backups: %v", backups)
	}
}
