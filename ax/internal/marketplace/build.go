package marketplace

import (
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"strings"

	"github.com/bogusyogi/rightkit/ax/internal/plugin"
)

// RemoteSource is the Claude source object for a plugin in another repository.
type RemoteSource struct {
	Source string `json:"source"`
	URL    string `json:"url"`
	Path   string `json:"path,omitempty"`
	Ref    string `json:"ref"`
	SHA    string `json:"sha,omitempty"`
}

// ClaudePlugin is one Claude marketplace entry. Source is a relative path
// string for a vendored plugin, otherwise a RemoteSource.
type ClaudePlugin struct {
	Name        string `json:"name"`
	Source      any    `json:"source"`
	Description string `json:"description"`
	Version     string `json:"version,omitempty"`
	Category    string `json:"category,omitempty"`
}

// Owner is the marketplace owner.
type Owner struct {
	Name string `json:"name"`
}

// ClaudeMarketplace is .claude-plugin/marketplace.json.
type ClaudeMarketplace struct {
	Schema  string         `json:"$schema"`
	Name    string         `json:"name"`
	Owner   Owner          `json:"owner"`
	Plugins []ClaudePlugin `json:"plugins"`
}

// LocalSource is the Codex source object.
type LocalSource struct {
	Source string `json:"source"`
	Path   string `json:"path"`
}

// Policy is the Codex install policy.
type Policy struct {
	Installation   string `json:"installation"`
	Authentication string `json:"authentication"`
}

// CodexPlugin is one Codex marketplace entry.
type CodexPlugin struct {
	Name     string      `json:"name"`
	Source   LocalSource `json:"source"`
	Policy   Policy      `json:"policy"`
	Category string      `json:"category,omitempty"`
}

// CodexMarketplace is .agents/plugins/marketplace.json.
type CodexMarketplace struct {
	Name    string        `json:"name"`
	Plugins []CodexPlugin `json:"plugins"`
}

// File is one generated manifest; Path is slash-separated and relative.
type File struct {
	Path    string
	Content string
}

// BuildClaudeMarketplace builds the Claude manifest from a validated list.
func BuildClaudeMarketplace(list *SourceList) ClaudeMarketplace {
	plugins := []ClaudePlugin{}
	for _, entry := range list.Plugins {
		spec, ok := entry.host(HostClaude)
		if !ok {
			continue
		}
		var source any = spec.Local
		if spec.Local == "" {
			remote := RemoteSource{Source: "git-subdir", URL: entry.URL, Path: spec.Path, Ref: entry.Ref, SHA: entry.SHA}
			if spec.Path == "." {
				remote.Source = "url"
				remote.Path = ""
			}
			source = remote
		}
		plugins = append(plugins, ClaudePlugin{Name: entry.Name, Source: source, Description: entry.Description, Version: entry.Version, Category: entry.Category})
	}
	return ClaudeMarketplace{Schema: ClaudeMarketplaceSchema, Name: list.Name, Owner: Owner{Name: list.OwnerName}, Plugins: plugins}
}

// BuildCodexMarketplace lists only plugins vendored in this repository
// (hosts.codex.local), because only the `local` source shape is evidenced.
// The second result names the plugins left out.
func BuildCodexMarketplace(list *SourceList) (CodexMarketplace, []string) {
	plugins := []CodexPlugin{}
	skipped := []string{}
	for _, entry := range list.Plugins {
		spec, ok := entry.host(HostCodex)
		if !ok {
			continue
		}
		if spec.Local == "" {
			skipped = append(skipped, entry.Name)
			continue
		}
		plugins = append(plugins, CodexPlugin{
			Name:     entry.Name,
			Source:   LocalSource{Source: "local", Path: spec.Local},
			Policy:   Policy{Installation: "AVAILABLE", Authentication: "ON_INSTALL"},
			Category: entry.Category,
		})
	}
	return CodexMarketplace{Name: list.Name, Plugins: plugins}, skipped
}

// The ordered forms below fix the key order of the generated files.

func claudeOrdered(manifest ClaudeMarketplace) *object {
	plugins := []any{}
	for _, item := range manifest.Plugins {
		var source any = item.Source
		if remote, ok := item.Source.(RemoteSource); ok {
			out := newObject().set("source", remote.Source).set("url", remote.URL)
			if remote.Path != "" {
				out.set("path", remote.Path)
			}
			out.set("ref", remote.Ref)
			if remote.SHA != "" {
				out.set("sha", remote.SHA)
			}
			source = out
		}
		entry := newObject().set("name", item.Name).set("source", source).set("description", item.Description)
		if item.Version != "" {
			entry.set("version", item.Version)
		}
		if item.Category != "" {
			entry.set("category", item.Category)
		}
		plugins = append(plugins, entry)
	}
	return newObject().
		set("$schema", manifest.Schema).
		set("name", manifest.Name).
		set("owner", newObject().set("name", manifest.Owner.Name)).
		set("plugins", plugins)
}

func codexOrdered(manifest CodexMarketplace) *object {
	plugins := []any{}
	for _, item := range manifest.Plugins {
		entry := newObject().
			set("name", item.Name).
			set("source", newObject().set("source", item.Source.Source).set("path", item.Source.Path)).
			set("policy", newObject().set("installation", item.Policy.Installation).set("authentication", item.Policy.Authentication))
		if item.Category != "" {
			entry.set("category", item.Category)
		}
		plugins = append(plugins, entry)
	}
	return newObject().set("name", manifest.Name).set("plugins", plugins)
}

func render(value any) string {
	var out strings.Builder
	writeJSON(&out, value, "  ", "")
	out.WriteByte('\n')
	return out.String()
}

// RenderMarketplaceFiles renders the Claude manifest always and the Codex one
// only when it has entries. The second result names the Codex plugins left out.
func RenderMarketplaceFiles(list *SourceList) ([]File, []string) {
	files := []File{{Path: ClaudeMarketplacePath, Content: render(claudeOrdered(BuildClaudeMarketplace(list)))}}
	codex, skipped := BuildCodexMarketplace(list)
	if len(codex.Plugins) > 0 {
		files = append(files, File{Path: CodexMarketplacePath, Content: render(codexOrdered(codex))})
	}
	return files, skipped
}

// BuildOptions configures Build.
type BuildOptions struct {
	SourcesPath string // already absolute
	OutDir      string // already absolute
	Check       bool

	allowFileURLs bool // tests only
}

// BuildResult is what `marketplace build` prints.
type BuildResult struct {
	Ok       bool             `json:"ok"`
	Written  []string         `json:"written"`
	Drift    []string         `json:"drift"`
	Findings []plugin.Finding `json:"findings"`
}

// Build writes the generated manifests under OutDir, or (Check) reports drift.
// The error is a failure to read or write a manifest; the result is then not Ok.
func Build(opts BuildOptions) (BuildResult, error) {
	result := BuildResult{Written: []string{}, Drift: []string{}, Findings: []plugin.Finding{}}
	list, findings := ReadSourceList(opts.SourcesPath, opts.allowFileURLs)
	result.Findings = append(result.Findings, findings...)
	if list == nil {
		return result, nil
	}
	files, skipped := RenderMarketplaceFiles(list)
	for _, file := range files {
		target := filepath.Join(opts.OutDir, filepath.FromSlash(file.Path))
		current, err := os.ReadFile(target)
		missing := errors.Is(err, fs.ErrNotExist)
		// ENOTDIR and the like also mean there is no file at target.
		if err != nil && !missing {
			if _, statErr := os.Stat(target); statErr == nil {
				return result, err
			}
			missing = true
		}
		if opts.Check {
			if missing || string(current) != file.Content {
				result.Drift = append(result.Drift, file.Path)
			}
			continue
		}
		if err := os.MkdirAll(filepath.Dir(target), 0o777); err != nil {
			return result, err
		}
		if err := os.WriteFile(target, []byte(file.Content), 0o666); err != nil {
			return result, err
		}
		result.Written = append(result.Written, target)
	}
	for _, name := range skipped {
		result.Findings = append(result.Findings, newFinding("marketplace-codex-remote", "info", "plugin has a codex host but no hosts.codex.local, so it is not in the Codex marketplace (only the local source shape is evidenced)", name, "ship the plugin's own .agents/plugins/marketplace.json, or vendor it and set hosts.codex.local"))
	}
	if opts.Check {
		for _, path := range result.Drift {
			result.Findings = append(result.Findings, newFinding("marketplace-drift", "error", "generated marketplace manifest is stale or missing", path, "run `right-ax marketplace build`"))
		}
	}
	result.Ok = !hasError(result.Findings)
	return result, nil
}
