package plugininstall

import (
	"bytes"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"strconv"
	"strings"
)

type BundleAuthor struct {
	Name  string `json:"name"`
	Email string `json:"email,omitempty"`
	URL   string `json:"url,omitempty"`
}

type BundleCopy struct {
	From     string `json:"from"`
	To       string `json:"to"`
	Optional bool   `json:"optional,omitempty"`
}

type BundleFile struct {
	From string `json:"from"`
	To   string `json:"to"`
}

type BundleHooks struct {
	Antigravity string `json:"antigravity,omitempty"`
	Claude      string `json:"claude,omitempty"`
	Codex       string `json:"codex,omitempty"`
}

type BundleAntigravityAgents struct {
	SourceDir string            `json:"sourceDir"`
	OutDir    string            `json:"outDir,omitempty"`
	ModelMap  map[string]string `json:"modelMap,omitempty"`
}

type BundleAntigravityManifest struct {
	DisplayName      string        `json:"displayName,omitempty"`
	Logo             string        `json:"logo,omitempty"`
	Homepage         string        `json:"homepage,omitempty"`
	Repository       string        `json:"repository,omitempty"`
	Author           *BundleAuthor `json:"author,omitempty"`
	SuggestedPrompts []string      `json:"suggestedPrompts,omitempty"`
	DropKeys         []string      `json:"dropKeys,omitempty"`
}

type BundleMarketplace struct {
	ClaudeFrom  string `json:"claudeFrom,omitempty"`
	CodexFrom   string `json:"codexFrom,omitempty"`
	Description string `json:"description,omitempty"`
}

type BundleSpec struct {
	SchemaVersion     int                        `json:"schemaVersion"`
	Kind              string                     `json:"kind"`
	ID                string                     `json:"id"`
	Version           string                     `json:"version,omitempty"`
	Description       string                     `json:"description"`
	Author            *BundleAuthor              `json:"author,omitempty"`
	License           string                     `json:"license,omitempty"`
	Homepage          string                     `json:"homepage,omitempty"`
	Repository        string                     `json:"repository,omitempty"`
	Keywords          []string                   `json:"keywords,omitempty"`
	PluginFolder      string                     `json:"pluginFolder,omitempty"`
	Copy              []BundleCopy               `json:"copy"`
	Rules             *BundleFile                `json:"rules,omitempty"`
	Logo              *BundleFile                `json:"logo,omitempty"`
	Readme            *BundleFile                `json:"readme,omitempty"`
	Hooks             BundleHooks                `json:"hooks,omitempty"`
	AntigravityAgents *BundleAntigravityAgents   `json:"antigravityAgents,omitempty"`
	Antigravity       *BundleAntigravityManifest `json:"antigravity,omitempty"`
	FlattenMuseSkills bool                       `json:"flattenMuseSkills,omitempty"`
	Marketplaces      *BundleMarketplace         `json:"marketplaces,omitempty"`
	Exclude           []string                   `json:"exclude,omitempty"`
	ExcludeSuffixes   []string                   `json:"excludeSuffixes,omitempty"`
}

type AssembleBundleOptions struct {
	SourceDir string
	OutDir    string
	Version   string
	Platform  string
}

type AssembleBundleResult struct {
	Status            string `json:"status"`
	Product           string `json:"product"`
	Version           string `json:"version"`
	Output            string `json:"output"`
	PluginDir         string `json:"pluginDir"`
	AntigravityAgents int    `json:"antigravityAgents"`
}

func DefaultAntigravityModelMap() map[string]string {
	return map[string]string{
		"opus":       "pro",
		"sonnet":     "pro",
		"haiku":      "flash",
		"pro":        "pro",
		"flash":      "flash",
		"flash_lite": "flash_lite",
		"inherit":    "inherit",
	}
}

func ParseBundleSpec(raw []byte) (BundleSpec, error) {
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.DisallowUnknownFields()
	var spec BundleSpec
	if err := dec.Decode(&spec); err != nil {
		return BundleSpec{}, fmt.Errorf("plugin-install: invalid bundle spec: %w", err)
	}
	if spec.SchemaVersion != 1 || spec.Kind != "right-plugin-bundle" {
		return BundleSpec{}, fmt.Errorf("plugin-install: bundle spec must have schemaVersion 1 and kind right-plugin-bundle")
	}
	if strings.TrimSpace(spec.ID) == "" {
		return BundleSpec{}, fmt.Errorf("plugin-install: bundle spec requires id")
	}
	if spec.PluginFolder == "" {
		spec.PluginFolder = "plugin"
	}
	return spec, nil
}

func AssembleBundle(spec BundleSpec, opts AssembleBundleOptions) (AssembleBundleResult, error) {
	srcRoot, err := filepath.Abs(opts.SourceDir)
	if err != nil || opts.SourceDir == "" {
		return AssembleBundleResult{}, fmt.Errorf("plugin-install: source directory is required")
	}
	outRoot, err := filepath.Abs(opts.OutDir)
	if err != nil || opts.OutDir == "" {
		return AssembleBundleResult{}, fmt.Errorf("plugin-install: output directory is required")
	}
	version := opts.Version
	if version == "" {
		version = spec.Version
	}
	if version == "" {
		return AssembleBundleResult{}, fmt.Errorf("plugin-install: version is required")
	}
	if !bundleSafeRel(spec.PluginFolder) {
		return AssembleBundleResult{}, fmt.Errorf("plugin-install: unsafe pluginFolder %q", spec.PluginFolder)
	}
	pluginDir := filepath.Join(outRoot, filepath.FromSlash(spec.PluginFolder))
	if err := os.MkdirAll(pluginDir, 0o755); err != nil {
		return AssembleBundleResult{}, err
	}
	excludes := spec.Exclude
	if len(excludes) == 0 {
		excludes = []string{"__pycache__", ".audit", ".cache", ".git", ".workbuddy-ai", "research-sources"}
	}
	suffixes := spec.ExcludeSuffixes
	if len(suffixes) == 0 {
		suffixes = []string{".pyc"}
	}
	for _, item := range spec.Copy {
		if !bundleSafeRel(item.From) || !bundleSafeRel(item.To) {
			return AssembleBundleResult{}, fmt.Errorf("plugin-install: unsafe copy path %q -> %q", item.From, item.To)
		}
		src := filepath.Join(srcRoot, filepath.FromSlash(item.From))
		info, err := os.Lstat(src)
		if os.IsNotExist(err) && item.Optional {
			continue
		}
		if err != nil {
			return AssembleBundleResult{}, fmt.Errorf("plugin-install: copy %s: %w", item.From, err)
		}
		dst := filepath.Join(pluginDir, filepath.FromSlash(item.To))
		if info.IsDir() {
			err = bundleCopyTree(src, dst, excludes, suffixes)
		} else {
			err = bundleCopyFile(src, dst, info.Mode()&0o111 != 0)
		}
		if err != nil {
			return AssembleBundleResult{}, err
		}
	}
	for _, f := range []*BundleFile{spec.Rules, spec.Logo, spec.Readme} {
		if f == nil || f.From == "" || f.To == "" {
			continue
		}
		if !bundleSafeRel(f.From) || !bundleSafeRel(f.To) {
			return AssembleBundleResult{}, fmt.Errorf("plugin-install: unsafe file path %q -> %q", f.From, f.To)
		}
		if err := bundleCopyFile(filepath.Join(srcRoot, filepath.FromSlash(f.From)), filepath.Join(pluginDir, filepath.FromSlash(f.To)), false); err != nil {
			return AssembleBundleResult{}, err
		}
	}
	if spec.Hooks.Antigravity != "" {
		if !bundleSafeRel(spec.Hooks.Antigravity) {
			return AssembleBundleResult{}, fmt.Errorf("plugin-install: unsafe antigravity hooks path %q", spec.Hooks.Antigravity)
		}
		if err := bundleCopyFile(filepath.Join(srcRoot, filepath.FromSlash(spec.Hooks.Antigravity)), filepath.Join(pluginDir, "hooks.json"), false); err != nil {
			return AssembleBundleResult{}, err
		}
	}
	if spec.Hooks.Claude != "" {
		if !bundleSafeRel(spec.Hooks.Claude) {
			return AssembleBundleResult{}, fmt.Errorf("plugin-install: unsafe claude hooks path %q", spec.Hooks.Claude)
		}
		if err := bundleCopyFile(filepath.Join(srcRoot, filepath.FromSlash(spec.Hooks.Claude)), filepath.Join(pluginDir, "hooks", "claude-hooks.json"), false); err != nil {
			return AssembleBundleResult{}, err
		}
		claudeManifest := filepath.Join(pluginDir, ".claude-plugin", "plugin.json")
		if doc, err := bundleReadJSON(claudeManifest); err == nil {
			doc["hooks"] = "./hooks/claude-hooks.json"
			if err := bundleWriteJSON(claudeManifest, doc); err != nil {
				return AssembleBundleResult{}, err
			}
		}
	}
	agentCount := 0
	if spec.AntigravityAgents != nil {
		n, err := ProjectAntigravityAgents(pluginDir, *spec.AntigravityAgents)
		if err != nil {
			return AssembleBundleResult{}, err
		}
		agentCount = n
	}
	if spec.Antigravity != nil {
		if err := NormalizeAntigravityManifest(pluginDir, *spec.Antigravity); err != nil {
			return AssembleBundleResult{}, err
		}
	}
	if spec.FlattenMuseSkills {
		if err := RewriteMuseSkillPaths(pluginDir); err != nil {
			return AssembleBundleResult{}, err
		}
	}
	if err := WriteRootManifest(pluginDir, spec, version); err != nil {
		return AssembleBundleResult{}, err
	}
	if spec.Marketplaces != nil {
		if err := writeBundleMarketplaces(srcRoot, outRoot, spec, *spec.Marketplaces); err != nil {
			return AssembleBundleResult{}, err
		}
	}
	_ = opts.Platform
	return AssembleBundleResult{
		Status:            "complete",
		Product:           spec.ID,
		Version:           version,
		Output:            outRoot,
		PluginDir:         pluginDir,
		AntigravityAgents: agentCount,
	}, nil
}

func ProjectAntigravityAgents(pluginDir string, spec BundleAntigravityAgents) (int, error) {
	if strings.TrimSpace(spec.SourceDir) == "" {
		return 0, nil
	}
	srcDir := filepath.Join(pluginDir, filepath.FromSlash(spec.SourceDir))
	entries, err := os.ReadDir(srcDir)
	if os.IsNotExist(err) {
		return 0, nil
	}
	if err != nil {
		return 0, err
	}
	outRel := spec.OutDir
	if outRel == "" {
		outRel = "agents"
	}
	outDir := filepath.Join(pluginDir, filepath.FromSlash(outRel))
	modelMap := DefaultAntigravityModelMap()
	for k, v := range spec.ModelMap {
		modelMap[strings.ToLower(strings.TrimSpace(k))] = strings.TrimSpace(v)
	}
	count := 0
	for _, entry := range entries {
		if entry.IsDir() || !strings.HasSuffix(entry.Name(), ".md") {
			continue
		}
		raw, err := os.ReadFile(filepath.Join(srcDir, entry.Name()))
		if err != nil {
			return count, err
		}
		projected, ok, err := ConvertClaudeAgentToAntigravity(raw, strings.TrimSuffix(entry.Name(), ".md"), modelMap)
		if err != nil {
			return count, err
		}
		if !ok {
			continue
		}
		if err := os.MkdirAll(outDir, 0o755); err != nil {
			return count, err
		}
		if err := os.WriteFile(filepath.Join(outDir, entry.Name()), projected, 0o644); err != nil {
			return count, err
		}
		count++
	}
	return count, nil
}

func ConvertClaudeAgentToAntigravity(raw []byte, fallbackName string, modelMap map[string]string) ([]byte, bool, error) {
	text := strings.ReplaceAll(string(raw), "\r\n", "\n")
	if !strings.HasPrefix(text, "---\n") {
		return nil, false, nil
	}
	end := strings.Index(text[4:], "\n---\n")
	if end < 0 {
		return nil, false, nil
	}
	header := text[4 : 4+end]
	body := text[4+end+5:]

	name, description, model := fallbackName, "", ""
	var tools []string
	for _, line := range strings.Split(header, "\n") {
		key, val, ok := strings.Cut(line, ":")
		if !ok {
			continue
		}
		key, val = strings.TrimSpace(key), strings.TrimSpace(val)
		switch key {
		case "name":
			name = bundleTrimQuotes(val)
		case "description":
			description = bundleTrimQuotes(val)
		case "model":
			model = strings.ToLower(bundleTrimQuotes(val))
		case "tools":
			for _, part := range strings.Split(bundleTrimQuotes(val), ",") {
				if p := strings.TrimSpace(part); p != "" {
					tools = append(tools, p)
				}
			}
		}
	}
	if name == "" {
		return nil, false, fmt.Errorf("agent lacks name")
	}
	if description == "" {
		description = name
	}
	tier := "inherit"
	if mapped, ok := modelMap[model]; ok && mapped != "" {
		tier = mapped
	}
	writeTools, subagentTools := false, false
	for _, t := range tools {
		switch strings.ToLower(t) {
		case "edit", "write", "multiedit", "notebookedit":
			writeTools = true
		case "agent":
			subagentTools = true
		}
	}
	var b strings.Builder
	b.WriteString("---\n")
	fmt.Fprintf(&b, "name: %s\n", name)
	fmt.Fprintf(&b, "description: %s\n", strconv.Quote(description))
	fmt.Fprintf(&b, "model: %s\n", tier)
	fmt.Fprintf(&b, "enableWriteTools: %t\n", writeTools)
	if subagentTools {
		b.WriteString("enableSubagentTools: true\n")
	}
	b.WriteString("---\n")
	b.WriteString(body)
	return []byte(b.String()), true, nil
}

func NormalizeAntigravityManifest(pluginDir string, spec BundleAntigravityManifest) error {
	path := filepath.Join(pluginDir, ".antigravity-plugin", "plugin.json")
	doc, err := bundleReadJSON(path)
	if err != nil {
		return err
	}
	if spec.DisplayName != "" {
		doc["displayName"] = spec.DisplayName
	}
	if spec.Logo != "" {
		if _, err := os.Stat(filepath.Join(pluginDir, filepath.FromSlash(strings.TrimPrefix(spec.Logo, "./")))); err != nil {
			return fmt.Errorf("plugin-install: antigravity logo %s missing in plugin", spec.Logo)
		}
		doc["logo"] = spec.Logo
	}
	if spec.Homepage != "" {
		doc["homepage"] = spec.Homepage
	}
	if spec.Repository != "" {
		doc["repository"] = spec.Repository
	}
	if spec.Author != nil && spec.Author.Name != "" {
		doc["author"] = spec.Author
	}
	if len(spec.SuggestedPrompts) > 0 {
		doc["suggestedPrompts"] = spec.SuggestedPrompts
	}
	drop := spec.DropKeys
	if len(drop) == 0 {
		drop = []string{"keywords", "license"}
	}
	for _, k := range drop {
		delete(doc, k)
	}
	return bundleWriteJSON(path, doc)
}

func RewriteMuseSkillPaths(pluginDir string) error {
	path := filepath.Join(pluginDir, ".muse-plugin", "plugin.json")
	doc, err := bundleReadJSON(path)
	if os.IsNotExist(err) {
		return nil
	}
	if err != nil {
		return err
	}
	caps, _ := doc["capabilities"].(map[string]any)
	if caps == nil {
		return nil
	}
	skills, _ := caps["skills"].([]any)
	changed := false
	for _, item := range skills {
		entry, _ := item.(map[string]any)
		if entry == nil {
			continue
		}
		id, _ := entry["id"].(string)
		oldPath, _ := entry["path"].(string)
		if id == "" || !strings.HasPrefix(oldPath, "library/") {
			continue
		}
		flat := "skills/" + id + "/SKILL.md"
		if _, err := os.Stat(filepath.Join(pluginDir, filepath.FromSlash(flat))); err == nil {
			entry["path"] = flat
			changed = true
		}
	}
	if !changed {
		return nil
	}
	return bundleWriteJSON(path, doc)
}

func WriteRootManifest(pluginDir string, spec BundleSpec, version string) error {
	doc := map[string]any{
		"$schema":     "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
		"name":        spec.ID,
		"version":     version,
		"description": spec.Description,
	}
	if spec.Author != nil && spec.Author.Name != "" {
		doc["author"] = spec.Author
	}
	if spec.License != "" {
		doc["license"] = spec.License
	}
	if spec.Homepage != "" {
		doc["homepage"] = spec.Homepage
	}
	if spec.Repository != "" {
		doc["repository"] = spec.Repository
	}
	if len(spec.Keywords) > 0 {
		kw := append([]string(nil), spec.Keywords...)
		sort.Strings(kw)
		doc["keywords"] = kw
	}
	if codex, err := bundleReadJSON(filepath.Join(pluginDir, ".codex-plugin", "plugin.json")); err == nil {
		openai := map[string]any{}
		for _, key := range []string{"skills", "hooks", "interface"} {
			if value, ok := codex[key]; ok {
				openai[key] = value
			}
		}
		doc["extensions"] = map[string]any{"com.openai": openai}
	}
	return bundleWriteJSON(filepath.Join(pluginDir, "plugin.json"), doc)
}

func writeBundleMarketplaces(srcRoot, outRoot string, spec BundleSpec, m BundleMarketplace) error {
	relPlugin := "./" + spec.PluginFolder
	if m.ClaudeFrom != "" {
		doc, err := bundleReadJSON(filepath.Join(srcRoot, filepath.FromSlash(m.ClaudeFrom)))
		if err != nil {
			return err
		}
		if _, ok := doc["description"]; !ok && m.Description != "" {
			doc["description"] = m.Description
		}
		if err := setMarketplacePluginSource(doc, spec.ID, func(entry map[string]any) { entry["source"] = relPlugin }); err != nil {
			return err
		}
		if err := bundleWriteJSON(filepath.Join(outRoot, ".claude-plugin", "marketplace.json"), doc); err != nil {
			return err
		}
	}
	if m.CodexFrom != "" {
		doc, err := bundleReadJSON(filepath.Join(srcRoot, filepath.FromSlash(m.CodexFrom)))
		if err != nil {
			return err
		}
		if err := setMarketplacePluginSource(doc, spec.ID, func(entry map[string]any) {
			src, _ := entry["source"].(map[string]any)
			if src == nil {
				src = map[string]any{"source": "local"}
			}
			src["path"] = relPlugin
			entry["source"] = src
		}); err != nil {
			return err
		}
		if err := bundleWriteJSON(filepath.Join(outRoot, ".agents", "plugins", "marketplace.json"), doc); err != nil {
			return err
		}
	}
	return nil
}

func setMarketplacePluginSource(doc map[string]any, id string, set func(map[string]any)) error {
	plugins, _ := doc["plugins"].([]any)
	found := false
	for _, p := range plugins {
		entry, _ := p.(map[string]any)
		if entry != nil && entry["name"] == id {
			set(entry)
			found = true
		}
	}
	if !found {
		return fmt.Errorf("plugin-install: marketplace lists no plugin named %s", id)
	}
	return nil
}

func runAssembleCLI(args []string, out, errOut io.Writer) int {
	fs := flag.NewFlagSet("right-plugin assemble", flag.ContinueOnError)
	fs.SetOutput(io.Discard)
	specFile := fs.String("spec", "", "")
	source := fs.String("source", "", "")
	outDir := fs.String("out", "", "")
	version := fs.String("version", "", "")
	platform := fs.String("platform", runtime.GOOS, "")
	if err := fs.Parse(args); err != nil || fs.NArg() != 0 || *specFile == "" || *source == "" || *outDir == "" {
		fmt.Fprintf(errOut, "right-plugin: usage: right-plugin assemble --spec FILE --source DIR --out DIR [--version VER] [--platform OS]\n")
		return ExitUsage
	}
	raw, err := os.ReadFile(*specFile)
	if err != nil {
		fmt.Fprintf(errOut, "right-plugin: %v\n", err)
		return ExitUsage
	}
	spec, err := ParseBundleSpec(raw)
	if err != nil {
		fmt.Fprintf(errOut, "right-plugin: %v\n", err)
		return ExitUsage
	}
	res, err := AssembleBundle(spec, AssembleBundleOptions{
		SourceDir: *source,
		OutDir:    *outDir,
		Version:   *version,
		Platform:  *platform,
	})
	if err != nil {
		fmt.Fprintf(errOut, "right-plugin: %v\n", err)
		return ExitFailed
	}
	enc := json.NewEncoder(out)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", "  ")
	if err := enc.Encode(res); err != nil {
		return ExitFailed
	}
	return ExitOK
}

func bundleTrimQuotes(s string) string {
	s = strings.TrimSpace(s)
	if len(s) >= 2 && (s[0] == '"' || s[0] == '\'') && s[len(s)-1] == s[0] {
		return s[1 : len(s)-1]
	}
	return s
}

func bundleSafeRel(rel string) bool {
	if rel == "" || strings.ContainsAny(rel, "\\\x00:") || strings.HasPrefix(rel, "/") {
		return false
	}
	for _, part := range strings.Split(rel, "/") {
		if part == "" || part == "." || part == ".." {
			return false
		}
	}
	return true
}

func bundleCopyTree(src, dst string, excludes, suffixes []string) error {
	return filepath.WalkDir(src, func(p string, d os.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		rel, err := filepath.Rel(src, p)
		if err != nil {
			return err
		}
		slash := filepath.ToSlash(rel)
		if slash != "." && bundleExcluded(slash, excludes, suffixes) {
			if d.IsDir() {
				return filepath.SkipDir
			}
			return nil
		}
		target := filepath.Join(dst, filepath.FromSlash(slash))
		switch {
		case d.IsDir():
			return os.MkdirAll(target, 0o755)
		case d.Type().IsRegular():
			execBit := false
			if fi, err := d.Info(); err == nil && fi.Mode()&0o111 != 0 {
				execBit = true
			}
			return bundleCopyFile(p, target, execBit)
		default:
			return fmt.Errorf("plugin-install: %s is not a regular file", p)
		}
	})
}

func bundleExcluded(rel string, names, suffixes []string) bool {
	lower := strings.ToLower(rel)
	for _, part := range strings.Split(lower, "/") {
		for _, n := range names {
			if part == strings.ToLower(n) {
				return true
			}
		}
	}
	for _, s := range suffixes {
		if strings.HasSuffix(lower, strings.ToLower(s)) {
			return true
		}
	}
	return false
}

func bundleCopyFile(src, dst string, execBit bool) error {
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()
	mode := os.FileMode(0o644)
	if execBit {
		mode = 0o755
	}
	if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
		return err
	}
	out, err := os.OpenFile(dst, os.O_WRONLY|os.O_CREATE|os.O_TRUNC, mode)
	if err != nil {
		return err
	}
	if _, err := io.Copy(out, in); err != nil {
		out.Close()
		return err
	}
	return out.Close()
}

func bundleReadJSON(path string) (map[string]any, error) {
	raw, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	var doc map[string]any
	if err := json.Unmarshal(raw, &doc); err != nil || doc == nil {
		return nil, fmt.Errorf("plugin-install: %s is not a JSON object", path)
	}
	return doc, nil
}

func bundleWriteJSON(path string, value any) error {
	var buf bytes.Buffer
	enc := json.NewEncoder(&buf)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", "  ")
	if err := enc.Encode(value); err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return err
	}
	return os.WriteFile(path, buf.Bytes(), 0o644)
}
