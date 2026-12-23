package marketplace

import (
	"encoding/json"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"testing"

	"github.com/bogusyogi/rightkit/ax/internal/plugin"
)

const (
	pulseDescription  = "Message AI chats on paired machines through Pulse chat; use when the user mentions another machine, the Dell/Mac, a chat elsewhere, or asks to tell/ask a session on another computer."
	scrapeDescription = "Scrape web pages into clean markdown with the scraperight CLI; use when the user asks to scrape a URL, crawl a site, or extract page content."
	portableSchema    = "https://agent-plugins.org/schemas/1.1.0/plugin.schema.json"
)

type m = map[string]any

func pulseEntry() m {
	return m{
		"name":        "pulse",
		"description": "Message AI chats on paired machines through Pulse chat.",
		"category":    "productivity",
		"version":     "0.1.0",
		"url":         "https://github.com/Orthic-Labs/pulse.git",
		"ref":         "main",
		"hosts":       m{"claude": m{"path": "plugins/claude/pulse"}, "codex": m{"path": "plugins/codex/pulse"}},
	}
}

func legionEntry() m {
	return m{
		"name":        "legion",
		"description": "Legion orchestrates capability selection and authority attachment for AI-assisted engineering.",
		"version":     "0.3.23",
		"url":         "https://github.com/Orthic-Labs/legion.git",
		"ref":         "main",
		"hosts":       m{"claude": m{"path": "."}},
	}
}

func listOf(entries ...any) m {
	return m{"schemaVersion": 1, "name": "right-suite", "owner": m{"name": "Orthic Labs"}, "plugins": entries}
}

func sources() m   { return listOf(pulseEntry(), legionEntry()) }
func pulseOnly() m { return listOf(pulseEntry()) }

func claudeOnly() m {
	list := pulseOnly()
	delete(hostsOf(list, 0), "codex")
	return list
}

func entryOf(list m, index int) m { return list["plugins"].([]any)[index].(m) }
func hostsOf(list m, index int) m { return entryOf(list, index)["hosts"].(m) }
func specOf(list m, index int, host string) m {
	return hostsOf(list, index)[host].(m)
}

func encode(t *testing.T, value any) []byte {
	t.Helper()
	data, err := json.Marshal(value)
	if err != nil {
		t.Fatal(err)
	}
	return data
}

func parse(t *testing.T, value any, allowFileURLs bool) (*SourceList, []plugin.Finding) {
	t.Helper()
	list, findings, err := ParseSourceList(encode(t, value), allowFileURLs)
	if err != nil {
		t.Fatal(err)
	}
	return list, findings
}

func writeFile(t *testing.T, root, rel, text string) {
	t.Helper()
	target := filepath.Join(root, filepath.FromSlash(rel))
	if err := os.MkdirAll(filepath.Dir(target), 0o777); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(target, []byte(text), 0o666); err != nil {
		t.Fatal(err)
	}
}

func writeList(t *testing.T, path string, value any) {
	t.Helper()
	writeFile(t, filepath.Dir(path), filepath.Base(path), string(encode(t, value)))
}

func readText(t *testing.T, path string) string {
	t.Helper()
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	return string(data)
}

func build(t *testing.T, opts BuildOptions) BuildResult {
	t.Helper()
	result, err := Build(opts)
	if err != nil {
		t.Fatal(err)
	}
	return result
}

func validate(t *testing.T, opts ValidateOptions) ValidateResult {
	t.Helper()
	result, err := Validate(opts)
	if err != nil {
		t.Fatal(err)
	}
	return result
}

func hasRule(findings []plugin.Finding, ruleID string) bool {
	return slices.ContainsFunc(findings, func(item plugin.Finding) bool { return item.RuleID == ruleID })
}

func skill(name, description string) string {
	return "---\nname: " + name + "\ndescription: " + description + "\n---\n\n# Skill\n"
}

// A checkout of the "pulse" repository holding a Claude-native plugin.
func pulseCheckout(t *testing.T, workspace, description, name, version string) {
	t.Helper()
	root := filepath.Join(workspace, "pulse", "plugins", "claude", "pulse")
	writeFile(t, root, ".claude-plugin/plugin.json", string(encode(t, m{"name": name, "version": version, "description": "Pulse Chat for Claude Code.", "author": m{"name": "Orthic Labs"}})))
	writeFile(t, root, "skills/pulse-bridge/SKILL.md", skill("pulse-bridge", description))
	writeFile(t, root, "hooks/hooks.json", `{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"sh \"${CLAUDE_PLUGIN_ROOT}/hooks/run-pulse.sh\" claude-hook","timeout":10}]}]}}`)
	writeFile(t, root, "hooks/run-pulse.sh", "#!/bin/sh\ncommand -v pulse >/dev/null 2>&1 || exit 0\nexec pulse chat claude-hook\n")
}

func portablePlugin(t *testing.T, root, name, version string) {
	t.Helper()
	writeFile(t, root, "plugin.json", string(encode(t, m{"$schema": portableSchema, "name": name, "version": version})))
	writeFile(t, root, "skills/"+name+"/SKILL.md", skill(name, scrapeDescription))
}

func TestWellFormedSourceListHasNoFindings(t *testing.T) {
	list, findings := parse(t, sources(), false)
	if list == nil || len(findings) != 0 {
		t.Fatalf("list %v findings %+v", list, findings)
	}
}

func TestSourceListRejections(t *testing.T) {
	setEntry := func(key string, value any) func(m) {
		return func(list m) { entryOf(list, 0)[key] = value }
	}
	setClaude := func(key string, value any) func(m) {
		return func(list m) { specOf(list, 0, "claude")[key] = value }
	}
	mutations := []func(m){
		setEntry("name", "Pulse Chat"),
		func(list m) { entryOf(list, 1)["name"] = "pulse" },
		setEntry("url", "http://github.com/Orthic-Labs/pulse.git"),
		setEntry("url", "git@github.com:Orthic-Labs/pulse.git"),
		setEntry("url", "file:///tmp/pulse"),
		setEntry("url", "https://user:secret@github.com/Orthic-Labs/pulse.git"),
		func(list m) { delete(entryOf(list, 0), "ref") },
		setEntry("ref", "has space"),
		setEntry("sha", "abc123"),
		setEntry("version", "one"),
		setEntry("description", "short"),
		setEntry("hosts", m{}),
		setEntry("hosts", m{"vim": m{"path": "."}}),
		setClaude("path", "../escape"),
		setClaude("path", "/abs/path"),
		setClaude("path", `a\b`),
		func(list m) { specOf(list, 0, "codex")["local"] = "plugins/pulse" },
		setClaude("local", "/abs/plugin"),
		setClaude("local", "./../escape"),
		setClaude("local", "./a/../b"),
		setClaude("local", "plugins/pulse"),
		setClaude("local", `.\plugins`),
		setClaude("local", "./"),
		setClaude("local", "C:/plugins/pulse"),
		setClaude("local", 5),
		func(list m) {
			hostsOf(list, 0)["claude"] = m{"local": "./plugins/pulse"}
			delete(entryOf(list, 0), "url")
		},
		func(list m) { list["schemaVersion"] = 2 },
		func(list m) { list["name"] = "Right Suite" },
		func(list m) { delete(list, "owner") },
	}
	for index, mutate := range mutations {
		input := sources()
		mutate(input)
		list, findings := parse(t, input, false)
		if list != nil || !hasError(findings) {
			t.Errorf("mutation %d accepted: %+v", index, findings)
		}
		for _, item := range findings {
			if strings.Contains(item.Evidence, "secret") {
				t.Errorf("mutation %d leaks a credential: %s", index, item.Evidence)
			}
		}
	}
	notArray := sources()
	notArray["plugins"] = "nope"
	if list, _ := parse(t, notArray, false); list != nil {
		t.Error("a non-array plugins was accepted")
	}
	if list, _ := parse(t, nil, false); list != nil {
		t.Error("null was accepted")
	}
}

func TestFileURLsNeedPermission(t *testing.T) {
	input := pulseOnly()
	entryOf(input, 0)["url"] = "file:///tmp/pulse"
	if list, _ := parse(t, input, false); list != nil {
		t.Error("file URL accepted by default")
	}
	if list, findings := parse(t, input, true); list == nil {
		t.Errorf("file URL refused when allowed: %+v", findings)
	}
}

func TestClaudeRemoteSources(t *testing.T) {
	list, _ := parse(t, sources(), false)
	manifest := BuildClaudeMarketplace(list)
	if manifest.Schema != "https://json.schemastore.org/claude-code-plugin-marketplace.json" || manifest.Name != "right-suite" || manifest.Owner.Name != "Orthic Labs" {
		t.Fatalf("header %+v", manifest)
	}
	want := ClaudePlugin{
		Name:        "pulse",
		Source:      RemoteSource{Source: "git-subdir", URL: "https://github.com/Orthic-Labs/pulse.git", Path: "plugins/claude/pulse", Ref: "main"},
		Description: "Message AI chats on paired machines through Pulse chat.",
		Version:     "0.1.0",
		Category:    "productivity",
	}
	if !reflect.DeepEqual(manifest.Plugins[0], want) {
		t.Errorf("pulse %+v", manifest.Plugins[0])
	}
	root := RemoteSource{Source: "url", URL: "https://github.com/Orthic-Labs/legion.git", Ref: "main"}
	if !reflect.DeepEqual(manifest.Plugins[1].Source, root) || manifest.Plugins[1].Category != "" {
		t.Errorf("legion %+v", manifest.Plugins[1])
	}
}

func TestPinnedShaIsCarried(t *testing.T) {
	input := pulseOnly()
	entryOf(input, 0)["sha"] = strings.Repeat("a", 40)
	list, _ := parse(t, input, false)
	source := BuildClaudeMarketplace(list).Plugins[0].Source.(RemoteSource)
	if source.SHA != strings.Repeat("a", 40) {
		t.Errorf("sha %q", source.SHA)
	}
}

func TestNoClaudeHostIsAbsentFromClaude(t *testing.T) {
	input := pulseOnly()
	delete(hostsOf(input, 0), "claude")
	list, findings := parse(t, input, false)
	if list == nil || !slices.ContainsFunc(findings, func(item plugin.Finding) bool { return item.Severity == "warning" }) {
		t.Fatalf("findings %+v", findings)
	}
	if plugins := BuildClaudeMarketplace(list).Plugins; len(plugins) != 0 {
		t.Errorf("plugins %+v", plugins)
	}
}

func localCodexPlugin(path string) CodexPlugin {
	return CodexPlugin{
		Name:     "pulse",
		Source:   LocalSource{Source: "local", Path: path},
		Policy:   Policy{Installation: "AVAILABLE", Authentication: "ON_INSTALL"},
		Category: "productivity",
	}
}

func TestCodexListsOnlyVendoredPlugins(t *testing.T) {
	input := pulseOnly()
	list, _ := parse(t, input, false)
	remote, omitted := BuildCodexMarketplace(list)
	if len(remote.Plugins) != 0 || !slices.Equal(omitted, []string{"pulse"}) {
		t.Fatalf("remote %+v omitted %v", remote, omitted)
	}
	specOf(input, 0, "codex")["local"] = "./plugins/pulse"
	list, _ = parse(t, input, false)
	local, _ := BuildCodexMarketplace(list)
	want := CodexMarketplace{Name: "right-suite", Plugins: []CodexPlugin{localCodexPlugin("./plugins/pulse")}}
	if !reflect.DeepEqual(local, want) {
		t.Errorf("local %+v", local)
	}
}

func paths(files []File) []string {
	out := []string{}
	for _, file := range files {
		out = append(out, file.Path)
	}
	return out
}

func TestRenderWritesCodexOnlyWithEntries(t *testing.T) {
	list, _ := parse(t, sources(), false)
	files, omitted := RenderMarketplaceFiles(list)
	if !slices.Equal(paths(files), []string{ClaudeMarketplacePath}) || !slices.Equal(omitted, []string{"pulse"}) {
		t.Fatalf("files %v omitted %v", paths(files), omitted)
	}
	input := sources()
	specOf(input, 0, "codex")["local"] = "./plugins/pulse"
	list, _ = parse(t, input, false)
	files, _ = RenderMarketplaceFiles(list)
	if !slices.Equal(paths(files), []string{ClaudeMarketplacePath, CodexMarketplacePath}) {
		t.Errorf("files %v", paths(files))
	}
}

func TestRenderMatchesJSONStringify(t *testing.T) {
	input := claudeOnly()
	entryOf(input, 0)["description"] = "Keeps <b> & \u2028 unescaped, like Node."
	list, _ := parse(t, input, false)
	files, _ := RenderMarketplaceFiles(list)
	if !strings.Contains(files[0].Content, "\"Keeps <b> & \u2028 unescaped, like Node.\"") {
		t.Errorf("content %q", files[0].Content)
	}
}

func TestGoldenRightPlugins(t *testing.T) {
	root := filepath.Join("testdata", "right-plugins")
	list, findings := ReadSourceList(filepath.Join(root, "marketplace", "plugins.json"), false)
	if list == nil || len(findings) != 0 {
		t.Fatalf("findings %+v", findings)
	}
	files, omitted := RenderMarketplaceFiles(list)
	if !slices.Equal(paths(files), []string{ClaudeMarketplacePath, CodexMarketplacePath}) || len(omitted) != 0 {
		t.Fatalf("files %v omitted %v", paths(files), omitted)
	}
	for _, file := range files {
		if want := readText(t, filepath.Join(root, filepath.FromSlash(file.Path))); file.Content != want {
			t.Errorf("%s differs:\n%s", file.Path, file.Content)
		}
	}
}

func TestBuildCheckReportsDrift(t *testing.T) {
	work := t.TempDir()
	sourcesPath := filepath.Join(work, "plugins.json")
	writeList(t, sourcesPath, sources())
	out := filepath.Join(work, "out")
	if built := build(t, BuildOptions{SourcesPath: sourcesPath, OutDir: out}); !built.Ok {
		t.Fatalf("findings %+v", built.Findings)
	}
	target := filepath.Join(out, ".claude-plugin", "marketplace.json")
	var written ClaudeMarketplace
	if err := json.Unmarshal([]byte(readText(t, target)), &written); err != nil || len(written.Plugins) != 2 {
		t.Fatalf("written %+v %v", written, err)
	}
	if !build(t, BuildOptions{SourcesPath: sourcesPath, OutDir: out, Check: true}).Ok {
		t.Error("fresh build reports drift")
	}
	writeFile(t, out, ".claude-plugin/marketplace.json", "{}\n")
	drift := build(t, BuildOptions{SourcesPath: sourcesPath, OutDir: out, Check: true})
	if drift.Ok || !slices.Equal(drift.Drift, []string{ClaudeMarketplacePath}) {
		t.Errorf("drift %+v", drift)
	}
	if build(t, BuildOptions{SourcesPath: sourcesPath, OutDir: filepath.Join(work, "nowhere"), Check: true}).Ok {
		t.Error("a missing manifest passed the check")
	}
}

func TestBuildRefusesInvalidList(t *testing.T) {
	work := t.TempDir()
	sourcesPath := filepath.Join(work, "plugins.json")
	input := sources()
	entryOf(input, 0)["ref"] = ""
	writeList(t, sourcesPath, input)
	if build(t, BuildOptions{SourcesPath: sourcesPath, OutDir: work}).Ok {
		t.Error("invalid list built")
	}
	if exists(filepath.Join(work, ".claude-plugin")) {
		t.Error("invalid list wrote files")
	}
	if build(t, BuildOptions{SourcesPath: filepath.Join(work, "missing.json"), OutDir: work}).Ok {
		t.Error("missing list built")
	}
}

// claudeFixture writes a one-plugin, claude-only source list.
func claudeFixture(t *testing.T) (string, string) {
	t.Helper()
	work := t.TempDir()
	sourcesPath := filepath.Join(work, "plugins.json")
	writeList(t, sourcesPath, claudeOnly())
	return work, sourcesPath
}

func TestValidateFromWorkspace(t *testing.T) {
	work, sourcesPath := claudeFixture(t)
	workspace := filepath.Join(work, "ws")
	pulseCheckout(t, workspace, pulseDescription, "pulse", "0.1.0")
	result := validate(t, ValidateOptions{SourcesPath: sourcesPath, Workspace: workspace, SkipDrift: true})
	if !result.Valid || len(result.Plugins) != 1 || result.Plugins[0].Host != "claude" {
		t.Fatalf("result %+v", result)
	}
	if source := result.Plugins[0].Source; source == nil || !strings.Contains(*source, "workspace checkout") {
		t.Errorf("source %v", source)
	}
}

func TestValidateVagueSkillDescription(t *testing.T) {
	work, sourcesPath := claudeFixture(t)
	workspace := filepath.Join(work, "ws")
	pulseCheckout(t, workspace, "A chat tool.", "pulse", "0.1.0")
	result := validate(t, ValidateOptions{SourcesPath: sourcesPath, Workspace: workspace, SkipDrift: true})
	if result.Valid || !hasRule(result.Plugins[0].Findings, "skill-description-length") {
		t.Fatalf("result %+v", result)
	}
}

func TestKnownIssuesWaivesValidateErrorsVisibly(t *testing.T) {
	work, sourcesPath := claudeFixture(t)
	input := claudeOnly()
	entryOf(input, 0)["knownIssues"] = "the pulse chat owns this description and is fixing it"
	writeList(t, sourcesPath, input)
	workspace := filepath.Join(work, "ws")
	pulseCheckout(t, workspace, "A chat tool.", "pulse", "0.1.0")
	result := validate(t, ValidateOptions{SourcesPath: sourcesPath, Workspace: workspace, SkipDrift: true})
	record := result.Plugins[0]
	if !result.Valid || record.Waived == nil || !hasError(record.Findings) || !hasRule(result.Findings, "marketplace-waived") {
		t.Fatalf("result %+v", result)
	}
	pulseCheckout(t, workspace, "A chat tool.", "other", "0.1.0")
	result = validate(t, ValidateOptions{SourcesPath: sourcesPath, Workspace: workspace, SkipDrift: true})
	if result.Valid || result.Plugins[0].Waived != nil {
		t.Errorf("an identity error was waived: %+v", result)
	}
}

func TestValidateNameAndVersionMismatch(t *testing.T) {
	work, sourcesPath := claudeFixture(t)
	renamed := filepath.Join(work, "renamed")
	pulseCheckout(t, renamed, pulseDescription, "pulse-bridge", "0.1.0")
	result := validate(t, ValidateOptions{SourcesPath: sourcesPath, Workspace: renamed, SkipDrift: true})
	if result.Valid || !hasRule(result.Plugins[0].Findings, "marketplace-plugin-name") {
		t.Errorf("renamed %+v", result)
	}
	bumped := filepath.Join(work, "bumped")
	pulseCheckout(t, bumped, pulseDescription, "pulse", "0.2.0")
	result = validate(t, ValidateOptions{SourcesPath: sourcesPath, Workspace: bumped, SkipDrift: true})
	if result.Valid || !hasRule(result.Plugins[0].Findings, "marketplace-plugin-version") {
		t.Errorf("bumped %+v", result)
	}
}

func TestValidateUnresolved(t *testing.T) {
	work, sourcesPath := claudeFixture(t)
	noCheckout := validate(t, ValidateOptions{SourcesPath: sourcesPath, Workspace: filepath.Join(work, "empty"), SkipDrift: true})
	if noCheckout.Valid || !hasRule(noCheckout.Plugins[0].Findings, "marketplace-plugin-unresolved") {
		t.Errorf("no checkout %+v", noCheckout)
	}
	noSource := validate(t, ValidateOptions{SourcesPath: sourcesPath, SkipDrift: true})
	if evidence := noSource.Plugins[0].Findings[0].Evidence; noSource.Valid || !strings.Contains(evidence, "--workspace") {
		t.Errorf("no source %q", evidence)
	}
	wrong := t.TempDir()
	if err := os.MkdirAll(filepath.Join(wrong, "pulse"), 0o777); err != nil {
		t.Fatal(err)
	}
	missing := validate(t, ValidateOptions{SourcesPath: sourcesPath, Workspace: wrong, SkipDrift: true})
	if evidence := missing.Plugins[0].Findings[0].Evidence; missing.Valid || !strings.Contains(evidence, "does not exist") {
		t.Errorf("missing path %q", evidence)
	}
}

func TestValidateStaleManifest(t *testing.T) {
	work, sourcesPath := claudeFixture(t)
	workspace := filepath.Join(work, "ws")
	pulseCheckout(t, workspace, pulseDescription, "pulse", "0.1.0")
	out := filepath.Join(work, "out")
	opts := ValidateOptions{SourcesPath: sourcesPath, OutDir: out, Workspace: workspace}
	before := validate(t, opts)
	if before.Valid || !hasRule(before.Findings, "marketplace-drift") {
		t.Errorf("before %+v", before)
	}
	build(t, BuildOptions{SourcesPath: sourcesPath, OutDir: out})
	if after := validate(t, opts); !after.Valid {
		t.Errorf("after %+v", after)
	}
}

// Needs git on PATH.
func TestValidateFetchClonesTheRef(t *testing.T) {
	work, sourcesPath := claudeFixture(t)
	writeFile(t, work, "gitconfig", "")
	t.Setenv("GIT_CONFIG_GLOBAL", filepath.Join(work, "gitconfig"))
	t.Setenv("GIT_CONFIG_NOSYSTEM", "1")
	// The user ignore and attributes files still default to ~/.config/git.
	t.Setenv("XDG_CONFIG_HOME", t.TempDir())
	// A git hook exports these, and they would aim git at the real repository.
	for _, name := range []string{"GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_OBJECT_DIRECTORY", "GIT_NAMESPACE"} {
		t.Setenv(name, "")
		os.Unsetenv(name)
	}
	repo := filepath.Join(work, "pulse")
	pulseCheckout(t, work, pulseDescription, "pulse", "0.1.0")
	git := func(args ...string) string {
		t.Helper()
		command := exec.Command("git", append([]string{"-c", "user.name=AX test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false"}, args...)...)
		command.Dir = repo
		out, err := command.Output()
		if err != nil {
			t.Fatalf("git %v: %v", args, err)
		}
		return strings.TrimSpace(string(out))
	}
	git("init", "-q", "-b", "main")
	git("add", ".")
	git("commit", "-q", "-m", "plugin")

	slashed := filepath.ToSlash(repo)
	if !strings.HasPrefix(slashed, "/") {
		slashed = "/" + slashed
	}
	input := claudeOnly()
	entryOf(input, 0)["url"] = (&url.URL{Scheme: "file", Path: slashed}).String()
	writeList(t, sourcesPath, input)
	opts := ValidateOptions{SourcesPath: sourcesPath, Fetch: true, SkipDrift: true, allowFileURLs: true}
	result := validate(t, opts)
	if !result.Valid || result.Plugins[0].Source == nil || !strings.Contains(*result.Plugins[0].Source, "cloned") {
		t.Fatalf("result %+v", result)
	}
	entryOf(input, 0)["sha"] = git("rev-parse", "HEAD")
	writeList(t, sourcesPath, input)
	if pinned := validate(t, opts); !pinned.Valid {
		t.Errorf("pinned %+v", pinned)
	}
	entryOf(input, 0)["ref"] = "no-such-branch"
	delete(entryOf(input, 0), "sha")
	writeList(t, sourcesPath, input)
	missing := validate(t, opts)
	if missing.Valid || !hasRule(missing.Plugins[0].Findings, "marketplace-plugin-unresolved") {
		t.Errorf("missing ref %+v", missing)
	}
}

func TestPortablePluginAtRepositoryRoot(t *testing.T) {
	work := t.TempDir()
	workspace := filepath.Join(work, "ws")
	portablePlugin(t, filepath.Join(workspace, "scraperight"), "scraperight", "0.1.0")
	sourcesPath := filepath.Join(work, "plugins.json")
	writeList(t, sourcesPath, listOf(m{
		"name":        "scraperight",
		"description": "Scrape web pages into markdown from the command line.",
		"version":     "0.1.0",
		"url":         "https://github.com/Orthic-Labs/scraperight.git",
		"ref":         "v0.1.0",
		"hosts":       m{"claude": m{"path": "."}},
	}))
	if result := validate(t, ValidateOptions{SourcesPath: sourcesPath, Workspace: workspace, SkipDrift: true}); !result.Valid {
		t.Errorf("result %+v", result)
	}
}

// ---- vendored plugins: hosts.<host>.local ----

func vendoredList(extra ...any) m {
	entries := append([]any{m{
		"name":        "pulse",
		"description": "Message AI chats on paired machines through Pulse chat.",
		"category":    "productivity",
		"version":     "0.1.0",
		"hosts":       m{"claude": m{"local": "./plugins/claude/pulse"}, "codex": m{"local": "./plugins/codex/pulse"}},
	}}, extra...)
	return listOf(entries...)
}

func vendoredLegion() m {
	entry := legionEntry()
	entry["category"] = "development"
	return entry
}

// vendoredRepo is a marketplace repository that vendors its plugins:
// <root>/marketplace/plugins.json plus plugins/ beside it.
func vendoredRepo(t *testing.T, description string, extra ...any) (string, string, string) {
	t.Helper()
	parent := t.TempDir()
	root := filepath.Join(parent, "right-plugins")
	claude := filepath.Join(root, "plugins", "claude", "pulse")
	writeFile(t, claude, ".claude-plugin/plugin.json", `{"name":"pulse","version":"0.1.0","description":"Pulse Chat for Claude Code.","author":{"name":"Orthic Labs"}}`)
	writeFile(t, claude, "skills/pulse-bridge/SKILL.md", skill("pulse-bridge", description))
	codex := filepath.Join(root, "plugins", "codex", "pulse")
	writeFile(t, codex, ".codex-plugin/plugin.json", `{"name":"pulse","version":"0.1.0","description":"Pulse Chat for Codex.","skills":"./skills/"}`)
	writeFile(t, codex, "skills/pulse-bridge/SKILL.md", skill("pulse-bridge", description))
	sourcesPath := filepath.Join(root, "marketplace", "plugins.json")
	writeList(t, sourcesPath, vendoredList(extra...))
	return parent, root, sourcesPath
}

func TestLocalHostNeedsNoURL(t *testing.T) {
	list, findings := parse(t, vendoredList(), false)
	if list == nil || len(findings) != 0 {
		t.Fatalf("findings %+v", findings)
	}
	wantClaude := []ClaudePlugin{{Name: "pulse", Source: "./plugins/claude/pulse", Description: "Message AI chats on paired machines through Pulse chat.", Version: "0.1.0", Category: "productivity"}}
	if got := BuildClaudeMarketplace(list).Plugins; !reflect.DeepEqual(got, wantClaude) {
		t.Errorf("claude %+v", got)
	}
	codex, _ := BuildCodexMarketplace(list)
	if !reflect.DeepEqual(codex.Plugins, []CodexPlugin{localCodexPlugin("./plugins/codex/pulse")}) {
		t.Errorf("codex %+v", codex.Plugins)
	}
	// A sha never leaks into a local source; a local entry beside a remote one keeps each shape.
	legion := vendoredLegion()
	legion["sha"] = strings.Repeat("a", 40)
	mixed, _ := parse(t, vendoredList(legion), false)
	plugins := BuildClaudeMarketplace(mixed).Plugins
	remote := RemoteSource{Source: "url", URL: "https://github.com/Orthic-Labs/legion.git", Ref: "main", SHA: strings.Repeat("a", 40)}
	if plugins[0].Source != "./plugins/claude/pulse" || !reflect.DeepEqual(plugins[1].Source, remote) {
		t.Errorf("mixed %+v", plugins)
	}
	// A host that is not local still needs its repository.
	needsURL := vendoredList()
	hostsOf(needsURL, 0)["codex"] = m{"path": "plugins/codex/pulse"}
	_, findings = parse(t, needsURL, false)
	if !slices.ContainsFunc(findings, func(item plugin.Finding) bool {
		return strings.Contains(item.Claim, ".url must be a public https git URL")
	}) {
		t.Errorf("needs url %+v", findings)
	}
	// local and path together: local wins for the source.
	both := vendoredList()
	specOf(both, 0, "claude")["path"] = "plugins/claude/pulse"
	list, _ = parse(t, both, false)
	if got := BuildClaudeMarketplace(list).Plugins[0].Source; got != "./plugins/claude/pulse" {
		t.Errorf("both %v", got)
	}
}

func TestLocalPathRefusals(t *testing.T) {
	values := []string{"/abs/plugin", "./../escape", "./a/../b", "plugins/pulse", `.\plugins`, "./", "C:/plugins/pulse", "//server/share", "./a//b"}
	for _, value := range values {
		for _, host := range Hosts {
			input := vendoredList()
			specOf(input, 0, host)["local"] = value
			list, findings := parse(t, input, false)
			claim := "hosts." + host + ".local must be a ./relative path inside the marketplace repository"
			named := slices.ContainsFunc(findings, func(item plugin.Finding) bool { return strings.Contains(item.Claim, claim) })
			if list != nil || !named {
				t.Errorf("%s %s: %+v", host, value, findings)
			}
		}
	}
}

func TestBuildThenValidateVendoringRepository(t *testing.T) {
	_, root, sourcesPath := vendoredRepo(t, pulseDescription, vendoredLegion())
	if built := build(t, BuildOptions{SourcesPath: sourcesPath, OutDir: root}); !built.Ok {
		t.Fatalf("findings %+v", built.Findings)
	}
	var claude ClaudeMarketplace
	if err := json.Unmarshal([]byte(readText(t, filepath.Join(root, ".claude-plugin", "marketplace.json"))), &claude); err != nil {
		t.Fatal(err)
	}
	remote, _ := claude.Plugins[1].Source.(map[string]any)
	if claude.Plugins[0].Source != "./plugins/claude/pulse" || remote["source"] != "url" {
		t.Errorf("claude %+v", claude.Plugins)
	}
	var codex CodexMarketplace
	if err := json.Unmarshal([]byte(readText(t, filepath.Join(root, ".agents", "plugins", "marketplace.json"))), &codex); err != nil {
		t.Fatal(err)
	}
	if len(codex.Plugins) != 1 || codex.Plugins[0].Source.Path != "./plugins/codex/pulse" {
		t.Errorf("codex %+v", codex.Plugins)
	}
	if !build(t, BuildOptions{SourcesPath: sourcesPath, OutDir: root, Check: true}).Ok {
		t.Error("fresh build reports drift")
	}
	// legion is a sibling checkout of the marketplace repository.
	portablePlugin(t, filepath.Join(filepath.Dir(root), "legion"), "legion", "0.3.23")
	opts := ValidateOptions{SourcesPath: sourcesPath, OutDir: root, Workspace: root}
	result := validate(t, opts)
	if !result.Valid {
		t.Fatalf("result %+v", result)
	}
	got := []string{}
	for _, record := range result.Plugins {
		got = append(got, record.Plugin+"/"+record.Host)
	}
	if !slices.Equal(got, []string{"pulse/claude", "pulse/codex", "legion/claude"}) {
		t.Fatalf("records %v", got)
	}
	if !strings.HasPrefix(*result.Plugins[0].Source, "local ./plugins/claude/pulse in marketplace repository ") {
		t.Errorf("local source %s", *result.Plugins[0].Source)
	}
	if source := *result.Plugins[2].Source; !strings.Contains(source, "workspace checkout ") || !strings.Contains(source, "legion") {
		t.Errorf("sibling source %s", source)
	}
	writeFile(t, root, ".claude-plugin/marketplace.json", "{}\n")
	stale := validate(t, opts)
	if stale.Valid || !hasRule(stale.Findings, "marketplace-drift") {
		t.Errorf("stale %+v", stale)
	}
}

func TestWorkspaceMayBeMarketplaceRoot(t *testing.T) {
	parent, root, sourcesPath := vendoredRepo(t, pulseDescription)
	cases := map[string]bool{root: true, parent: true, filepath.Join(parent, "elsewhere"): false, "": false}
	for workspace, want := range cases {
		if got := WorkspaceIsMarketplaceRoot(workspace, sourcesPath); got != want {
			t.Errorf("WorkspaceIsMarketplaceRoot(%q) = %v", workspace, got)
		}
	}
	if !validate(t, ValidateOptions{SourcesPath: sourcesPath, OutDir: root, SkipDrift: true}).Valid {
		t.Error("local entries do not resolve against --out")
	}
	if !validate(t, ValidateOptions{SourcesPath: sourcesPath, Workspace: root, SkipDrift: true}).Valid {
		t.Error("local entries do not resolve against --workspace")
	}
	noRoot := validate(t, ValidateOptions{SourcesPath: sourcesPath, SkipDrift: true})
	if noRoot.Valid || !unresolvedWith(noRoot.Plugins[0], "pass --out <marketplace repository root> or --workspace") {
		t.Errorf("no root %+v", noRoot)
	}
	// A repository entry whose own name matches the workspace directory resolves to the workspace itself.
	self := vendoredList()
	entryOf(self, 0)["url"] = "https://github.com/Orthic-Labs/right-plugins.git"
	entryOf(self, 0)["ref"] = "main"
	entryOf(self, 0)["hosts"] = m{"claude": m{"path": "plugins/claude/pulse"}}
	writeList(t, sourcesPath, self)
	viaSelf := validate(t, ValidateOptions{SourcesPath: sourcesPath, Workspace: root, SkipDrift: true})
	if !viaSelf.Valid {
		t.Fatalf("via self %+v", viaSelf)
	}
	if source := *viaSelf.Plugins[0].Source; !strings.Contains(source, "workspace checkout ") || !strings.Contains(source, "right-plugins") {
		t.Errorf("source %s", source)
	}
}

func unresolvedWith(record Record, text string) bool {
	return slices.ContainsFunc(record.Findings, func(item plugin.Finding) bool {
		return item.RuleID == "marketplace-plugin-unresolved" && strings.Contains(item.Evidence, text)
	})
}

func TestValidateLocalPluginFailures(t *testing.T) {
	_, root, sourcesPath := vendoredRepo(t, pulseDescription)
	list := vendoredList()
	specOf(list, 0, "claude")["local"] = "./plugins/nowhere"
	writeList(t, sourcesPath, list)
	gone := validate(t, ValidateOptions{SourcesPath: sourcesPath, OutDir: root, SkipDrift: true})
	if gone.Valid || !unresolvedWith(gone.Plugins[0], "local path ./plugins/nowhere does not exist in the marketplace repository") {
		t.Errorf("gone %+v", gone)
	}

	_, root, sourcesPath = vendoredRepo(t, "A chat tool.")
	vague := validate(t, ValidateOptions{SourcesPath: sourcesPath, OutDir: root, SkipDrift: true})
	if vague.Valid || !hasRule(vague.Plugins[0].Findings, "skill-description-length") {
		t.Errorf("vague %+v", vague)
	}

	// Identity checks still apply to a vendored plugin.
	_, root, sourcesPath = vendoredRepo(t, pulseDescription)
	wrong := vendoredList()
	entryOf(wrong, 0)["version"] = "9.9.9"
	writeList(t, sourcesPath, wrong)
	version := validate(t, ValidateOptions{SourcesPath: sourcesPath, OutDir: root, SkipDrift: true})
	if !slices.ContainsFunc(version.Plugins, func(record Record) bool { return hasRule(record.Findings, "marketplace-plugin-version") }) {
		t.Errorf("version %+v", version)
	}
}

// Needs a filesystem and account that allow symlinks.
func TestValidateRefusesSymlinkLeavingRepository(t *testing.T) {
	parent, root, sourcesPath := vendoredRepo(t, pulseDescription)
	outside := filepath.Join(parent, "outside-plugin")
	writeFile(t, outside, ".claude-plugin/plugin.json", `{"name":"pulse","version":"0.1.0","description":"Outside the repository."}`)
	if err := os.Symlink(outside, filepath.Join(root, "plugins", "linked")); err != nil {
		t.Fatal(err)
	}
	escaping := vendoredList()
	entryOf(escaping, 0)["hosts"] = m{"claude": m{"local": "./plugins/linked"}}
	writeList(t, sourcesPath, escaping)
	escaped := validate(t, ValidateOptions{SourcesPath: sourcesPath, OutDir: root, SkipDrift: true})
	if escaped.Valid || !unresolvedWith(escaped.Plugins[0], "escapes the marketplace repository") {
		t.Errorf("escaped %+v", escaped)
	}
}
