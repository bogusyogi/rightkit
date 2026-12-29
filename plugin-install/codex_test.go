package plugininstall

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
)

func TestCodexKeepsTheHookProgramOfEarlierReleasesOnly(t *testing.T) {
	f := newHostFixture(t, "codex")
	writeFixtureFile(t, filepath.Join(f.plugin, "core", "hooks", "legion-hook"), "launcher")
	spec, _ := FindHost(DefaultHosts(), "codex")
	cache := filepath.Join(f.home, ".codex", "plugins", "cache", "legion", "legion")
	kept := filepath.Join(cache, "0.9.9", "core", "hooks", "legion-hook")
	writeFixtureFile(t, kept, "still there")
	before := []string{"0.9.2", "0.9.3", "0.9.4", "0.9.5", "0.9.9", "0.9.10", "1.0.1", "1.0.2", "not-a-version"}
	if err := forwardOpenCodexSessions(spec, f.env, before); err != nil {
		t.Fatal(err)
	}
	for version, want := range map[string]bool{"0.9.10": true, "0.9.5": true, "0.9.4": true, "0.9.3": true, "0.9.2": false, "1.0.1": false, "1.0.2": false, "not-a-version": false} {
		raw, err := os.ReadFile(filepath.Join(cache, version, "core", "hooks", "legion-hook"))
		if (err == nil && string(raw) == "launcher") != want {
			t.Errorf("%s: kept %v, want %v", version, err == nil, want)
		}
	}
	if raw, _ := os.ReadFile(kept); string(raw) != "still there" {
		t.Errorf("a folder Codex left alone was rewritten: %q", raw)
	}
}

func TestCodexHoldingHooksBackIsSaidUntilEachIsApproved(t *testing.T) {
	f := newHostFixture(t, "codex")
	f.codexHooks(`{"PreToolUse":[{"hooks":[{"type":"command","command":"a"}]}],"SessionStart":[{"hooks":[{"type":"command","command":"b"}]}]}`)
	spec, _ := FindHost(DefaultHosts(), "codex")
	const (
		none   = "[plugins.\"legion@legion\"]\nenabled = true\n"
		first  = "[hooks.state.\"legion@legion:core/hooks/codex.json:pre_tool_use:0:0\"]\ntrusted_hash = \"sha256:x\"\n"
		second = "[hooks.state.\"legion@legion:core/hooks/codex.json:session_start:0:0\"]\n"
	)
	for config, want := range map[string]Approval{
		none: ApprovalPending, first: ApprovalPending, first + second: ApprovalPending,
		first + second + "trusted_hash = \"sha256:y\"\n": ApprovalGiven, first + second + "enabled = false\n": ApprovalGiven,
	} {
		got := codexApproval(spec, f.env, config)
		if got != want || (got.notice(testProduct()) == "") != (want == ApprovalGiven) {
			t.Errorf("%q: %q, want %q", config, got, want)
		}
	}
	f.codexHooks(`{}`)
	if got := codexApproval(spec, f.env, none); got != "" {
		t.Errorf("a plugin without hooks waits for %q", got)
	}
}

func TestCodexOldLegionHooksAreEmptiedInPlace(t *testing.T) {
	f := newHostFixture(t, "codex")
	file := filepath.Join(f.home, ".codex", "hooks.json")
	dead, _ := json.Marshal(`sh "` + f.current + `/core/hooks/gone" codex pre_tool`)
	writeFixtureFile(t, file, `{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":`+string(dead)+`}]},{"hooks":[{"type":"command","command":"other <a> & b"}]}]}}`)
	spec, _ := FindHost(DefaultHosts(), "codex")
	if found := FindStray(spec, f.env); len(found) != 1 {
		t.Fatalf("found %+v", found)
	}
	if changed, err := RemoveStray(spec, f.env); err != nil || len(changed) != 1 {
		t.Fatalf("%v %v", changed, err)
	}
	raw, _ := os.ReadFile(file)
	var got struct {
		Hooks map[string][]struct {
			Matcher string
			Hooks   []struct{ Command string }
		}
	}
	if err := json.Unmarshal(raw, &got); err != nil {
		t.Fatal(err)
	}
	groups := got.Hooks["PreToolUse"]
	if len(groups) != 2 || len(groups[0].Hooks) != 0 || len(groups[1].Hooks) != 1 || groups[1].Hooks[0].Command != "other <a> & b" {
		t.Fatalf("Codex keeps approvals by position, so the emptied group stays: %s", raw)
	}
	if found := FindStray(spec, f.env); len(found) != 0 {
		t.Fatalf("still found %+v", found)
	}
}

func TestCodexIsAskedToTrustAgainOnlyAfterItsCopyWasReplaced(t *testing.T) {
	f := newHostFixture(t, "codex")
	f.codexHooks(`{"Stop":[{"hooks":[{"type":"command","command":"a"}]}]}`)
	f.codexConfig(f.current, "true")
	config := filepath.Join(f.home, ".codex", "config.toml")
	raw, err := os.ReadFile(config)
	if err != nil {
		t.Fatal(err)
	}
	writeFixtureFile(t, config, string(raw)+"\n[hooks.state.\"legion@legion:core/hooks/codex.json:stop:0:0\"]\ntrusted_hash = \"sha256:x\"\n")
	files := []string{".codex-plugin/plugin.json", "hooks.json", "core/hooks/codex.json"}
	cache := filepath.Join(f.home, ".codex", "plugins", "cache", "legion", "legion", "1.0.1")
	f.runner.effect = func([]string) { f.copyPlugin(cache, files...) } // Codex keeps the approvals it has recorded
	install := func() HostStatus {
		t.Helper()
		res, err := RunHostOperation(DefaultHosts(), f.env, OpInstall, HostOperationOptions{Only: []string{"codex"}, Confirm: true})
		if err != nil {
			t.Fatal(err)
		}
		return res.Hosts[0]
	}
	if got := install(); len(f.runner.calls) == 0 || got.Approval != ApprovalPending || got.Notice == "" {
		t.Fatalf("after `codex plugin add`: %+v, calls %v", got, f.runner.calls)
	}
	f.runner.calls = nil
	if got := install(); len(f.runner.calls) != 0 || got.Approval != ApprovalGiven {
		t.Fatalf("Codex already has these files: %+v, calls %v", got, f.runner.calls)
	}
}
