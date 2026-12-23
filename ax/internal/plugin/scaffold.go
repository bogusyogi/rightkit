package plugin

// Generates plugin.json / skills/<name>/SKILL.md / mcp.json from a repo's own
// package.json metadata. It never invents a capability: mcp.json is written
// only for a supplied serve command, and SKILL.md lists only existing files.
//
// Two shapes:
//   - legacy (no Cli): plugin.json + skills/<name>/SKILL.md, plus mcp.json when
//     a serve command is supplied.
//   - CLI-skill (Cli set, the suite default): ONE skill teaching the tool's
//     command line, plugin.json and the two host manifests. HookArgs adds
//     hooks/hooks.json and its shims.

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

// ScaffoldOptions configures ScaffoldPlugin; "" means not given.
type ScaffoldOptions struct {
	Name, Version, Description, License, Homepage string
	McpCommand, SkillName, Cli, SkillDescription  string
	Commands                                      []string
	HookArgs                                      string
	HookEvents                                    []string // nil means "use the default events"
	ReferencedFiles                               []string
}

// ScaffoldResult lists the files written.
type ScaffoldResult struct{ Written []string }

var (
	npmScope   = regexp.MustCompile(`^@[^/]+/`)
	nameJunk   = regexp.MustCompile(`[^a-z0-9.-]+`)
	doubledSep = regexp.MustCompile(`(--|\.\.)+`)
	kebabSkill = regexp.MustCompile(`^[a-z0-9]+(?:-[a-z0-9]+)*$`)
)

func sanitizeName(raw string) string {
	name := nameJunk.ReplaceAllString(npmScope.ReplaceAllString(strings.ToLower(raw), ""), "-")
	name = doubledSep.ReplaceAllString(strings.Trim(name, ".-"), "-")
	if len(name) > 64 {
		name = name[:64]
	}
	if name == "" {
		return "plugin"
	}
	return name
}

func readPackageJSON(repoPath string) *object {
	document, err := readJSONFile(filepath.Join(repoPath, "package.json"))
	if err != nil {
		return nil
	}
	pkg, _ := document.(*object)
	return pkg
}

// chosen is `option ?? pkg[key]`.
func chosen(option string, pkg *object, key string) any {
	if option != "" {
		return option
	}
	return pkg.value(key)
}

// authorFor keeps the members agent-plugins 1.1.0 allows.
func authorFor(value any) any {
	if text, ok := value.(string); ok {
		return obj("name", text)
	}
	author, ok := value.(*object)
	if !ok {
		return value
	}
	out := newObject()
	for _, key := range author.keys {
		if key == "name" || key == "email" || key == "url" {
			out.set(key, author.vals[key])
		}
	}
	if len(out.keys) == 0 {
		return nil
	}
	return out
}

// repositoryFor returns the URL string agent-plugins 1.1.0 requires.
func repositoryFor(value any) any {
	if repository, ok := value.(*object); ok {
		return repository.value("url")
	}
	return value
}

func buildPluginManifest(repoPath string, opts ScaffoldOptions) *object {
	pkg := readPackageJSON(repoPath)
	rawName := chosen(opts.Name, pkg, "name")
	if rawName == nil {
		rawName = "plugin"
	}
	manifest := obj("$schema", schemaBase+SpecVersion+"/plugin.schema.json", "name", sanitizeName(jsString(rawName)))
	put := func(key string, value any) {
		if truthy(value) {
			manifest.set(key, value)
		}
	}
	put("version", chosen(opts.Version, pkg, "version"))
	put("description", chosen(opts.Description, pkg, "description"))
	if author := pkg.value("author"); truthy(author) {
		put("author", authorFor(author))
	}
	put("homepage", chosen(opts.Homepage, pkg, "homepage"))
	if repository := pkg.value("repository"); truthy(repository) {
		put("repository", repositoryFor(repository))
	}
	put("license", chosen(opts.License, pkg, "license"))
	if keywords, ok := pkg.value("keywords").([]any); ok && len(keywords) > 0 {
		manifest.set("keywords", keywords)
	}
	return manifest
}

func buildSkillMarkdown(repoPath string, manifest *object, opts ScaffoldOptions) string {
	name, _ := manifest.str("name")
	skillName := opts.SkillName
	if skillName == "" {
		skillName = name
	}
	description := "Agent-plugins.org packaging for " + name + "."
	if raw := manifest.value("description"); raw != nil {
		description = jsString(raw)
	}
	lines := []string{"---", "name: " + skillName, "description: " + description, "---", "", "# " + skillName, "", description, ""}
	var known []string
	for _, path := range opts.ReferencedFiles {
		if exists(filepath.Join(repoPath, path)) {
			known = append(known, path)
		}
	}
	if len(known) > 0 {
		lines = append(lines, "## Files shipped with this plugin", "")
		for _, path := range known {
			lines = append(lines, "- `"+path+"`")
		}
		lines = append(lines, "")
	}
	return strings.Join(lines, "\n")
}

// buildMcpManifest returns nil when there is no serve command.
func buildMcpManifest(mcpCommand string) *object {
	if mcpCommand == "" {
		return nil
	}
	server := obj("type", "stdio")
	if parts := jsFields(mcpCommand); len(parts) > 0 {
		server.set("command", parts[0])
		if len(parts) > 1 {
			args := []any{}
			for _, arg := range parts[1:] {
				args = append(args, arg)
			}
			server.set("args", args)
		}
	}
	return obj("$schema", schemaBase+SpecVersion+"/mcp.schema.json", "mcpServers", obj("default", server))
}

func cliBinary(cli string) (string, error) {
	bin := firstField(cli)
	if !bareProgram.MatchString(bin) {
		return "", fmt.Errorf("--cli needs a bare program name (for example \"scraperight\"), got %s", quoteJSON(cli))
	}
	return bin, nil
}

// BuildCliSkillMarkdown renders the CLI skill.
func BuildCliSkillMarkdown(cli, skillName, description string, commands []string) (string, error) {
	bin, err := cliBinary(cli)
	if err != nil {
		return "", err
	}
	lines := []string{
		"---",
		"name: " + skillName,
		"description: " + description,
		"---",
		"",
		"# " + skillName,
		"",
		"Drive `" + bin + "` from the shell with the Bash tool. Read results from stdout and treat a non-zero exit as failure.",
		"",
		"## Before you run it",
		"",
		"1. Check it is installed: `command -v " + bin + "` (Windows: `where " + bin + "`). If it is missing, tell the user the app is not installed; do not try to install it.",
		"2. Learn the interface from the binary, not from memory: `" + bin + " --help`, then `" + bin + " <command> --help` for the command you need.",
		"",
	}
	var names []string
	for _, command := range commands {
		if name := jsTrim(command); name != "" {
			names = append(names, name)
		}
	}
	if len(names) > 0 {
		lines = append(lines, "## Commands", "")
		for _, name := range names {
			lines = append(lines, "- `"+bin+" "+name+"`: run `"+bin+" "+name+" --help` for its flags.")
		}
		lines = append(lines, "")
	}
	lines = append(lines,
		"## Rules",
		"",
		"- Prefer a machine-readable flag (such as `--json`) when the command's `--help` lists one.",
		"- Pass user content as arguments or on stdin; never build a shell string from untrusted text.",
		"- Report the command you ran and its exit status when something fails.",
		"",
	)
	return strings.Join(lines, "\n"), nil
}

func claudeManifest(manifest *object) *object {
	out := obj("name", manifest.value("name"))
	for _, key := range []string{"version", "description", "author", "homepage", "repository", "license", "keywords"} {
		if value := manifest.value(key); truthy(value) {
			out.set(key, value)
		}
	}
	return out
}

func codexManifest(manifest *object) *object {
	out := obj("name", manifest.value("name"))
	for _, key := range []string{"version", "description"} {
		if value := manifest.value(key); truthy(value) {
			out.set(key, value)
		}
	}
	out.set("skills", "./skills/")
	return out
}

type writer struct {
	written []string
	err     error
}

// file writes one file; after a failure it does nothing.
func (w *writer) file(path string, data []byte) {
	if w.err != nil {
		return
	}
	if err := os.WriteFile(path, data, 0o666); err != nil {
		w.err = err
		return
	}
	w.written = append(w.written, path)
}

func (w *writer) dir(path string) {
	if w.err == nil {
		w.err = os.MkdirAll(path, 0o777)
	}
}

func (w *writer) json(path string, value any) {
	w.dir(filepath.Dir(path))
	w.file(path, []byte(stringify(value, true)+"\n"))
}

func scaffoldCliPlugin(repoPath string, opts ScaffoldOptions) (ScaffoldResult, error) {
	var none ScaffoldResult
	if opts.SkillDescription == "" {
		return none, errors.New("CLI-skill scaffolding needs a skill description (--skill-description): what the tool does, then \"use when the user asks to ...\" with real requests")
	}
	base := opts
	if base.Name == "" {
		base.Name = opts.Cli
	}
	if base.Description == "" {
		base.Description = opts.SkillDescription
	}
	manifest := buildPluginManifest(repoPath, base)
	skillName := opts.SkillName
	if skillName == "" {
		skillName, _ = manifest.str("name")
	}
	if !kebabSkill.MatchString(skillName) {
		return none, fmt.Errorf("skill name must be lowercase kebab-case, got %s", quoteJSON(skillName))
	}
	skill, err := BuildCliSkillMarkdown(opts.Cli, skillName, opts.SkillDescription, opts.Commands)
	if err != nil {
		return none, err
	}
	var rejected []string
	for _, item := range CheckSkillDescription(skill, skillName, "") {
		if item.Severity == "error" {
			rejected = append(rejected, item.Claim)
		}
	}
	if len(rejected) > 0 {
		return none, fmt.Errorf("skill description rejected by the description gate: %s", strings.Join(rejected, "; "))
	}

	// Built before anything is written so a bad hook argument leaves the tree untouched.
	var hooks *HooksBuild
	if opts.HookArgs != "" {
		built, err := BuildHooksFiles(opts.Cli, opts.HookArgs, opts.HookEvents)
		if err != nil {
			return none, err
		}
		hooks = &built
	}

	w := &writer{}
	w.json(filepath.Join(repoPath, "plugin.json"), manifest)
	w.json(filepath.Join(repoPath, ".claude-plugin", "plugin.json"), claudeManifest(manifest))
	w.json(filepath.Join(repoPath, ".codex-plugin", "plugin.json"), codexManifest(manifest))

	skillDir := filepath.Join(repoPath, "skills", skillName)
	w.dir(skillDir)
	w.file(filepath.Join(skillDir, "SKILL.md"), []byte(skill))

	if hooks != nil {
		w.dir(filepath.Join(repoPath, "hooks"))
		w.file(filepath.Join(repoPath, "hooks", "hooks.json"), hooks.Manifest)
		w.file(filepath.Join(repoPath, "hooks", hooks.ShimName), []byte(hooks.Script))
		w.file(filepath.Join(repoPath, "hooks", hooks.WindowsShimName), []byte(hooks.WindowsScript))
	}

	if mcp := buildMcpManifest(opts.McpCommand); mcp != nil {
		w.json(filepath.Join(repoPath, "mcp.json"), mcp)
	}
	return ScaffoldResult{Written: w.written}, w.err
}

// ScaffoldPlugin writes a plugin into repoPath.
func ScaffoldPlugin(repoPath string, opts ScaffoldOptions) (ScaffoldResult, error) {
	if opts.Cli != "" {
		return scaffoldCliPlugin(repoPath, opts)
	}
	if opts.HookArgs != "" {
		return ScaffoldResult{}, errors.New("hooks need --cli: a hook runs the tool's own command")
	}
	w := &writer{}
	manifest := buildPluginManifest(repoPath, opts)
	w.file(filepath.Join(repoPath, "plugin.json"), []byte(stringify(manifest, true)+"\n"))

	skillName := opts.SkillName
	if skillName == "" {
		skillName, _ = manifest.str("name")
	}
	skillDir := filepath.Join(repoPath, "skills", skillName)
	w.dir(skillDir)
	w.file(filepath.Join(skillDir, "SKILL.md"), []byte(buildSkillMarkdown(repoPath, manifest, opts)))

	if mcp := buildMcpManifest(opts.McpCommand); mcp != nil {
		w.file(filepath.Join(repoPath, "mcp.json"), []byte(stringify(mcp, true)+"\n"))
	}
	return ScaffoldResult{Written: w.written}, w.err
}
