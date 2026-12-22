// Package plugininstall registers one product's agent plugin with every coding
// harness on a computer, reads back what each harness recorded, and takes out the
// product's own earlier registrations.
package plugininstall

import (
	"encoding/json"
	"fmt"
	"path"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
)

// Product is all that differs between two products that use this package.
type Product struct {
	// ID is the plugin's name in every manifest and marketplace.
	ID          string `json:"id"`
	DisplayName string `json:"displayName"`
	// The marketplace names belong to this product alone: a harness keeps one
	// folder for a name, so two products under one name replace each other.
	ClaudeMarketplace string `json:"claudeMarketplace"`
	CodexMarketplace  string `json:"codexMarketplace"`
	// Harnesses limits the product to these ids. Empty means every harness.
	Harnesses []string `json:"harnesses,omitempty"`
	// PluginFolder is the plugin's folder in the payload, "plugin" when empty.
	PluginFolder string `json:"pluginFolder,omitempty"`
	// ReleaseFile is a payload file whose releaseVersion is read when the
	// plugin's own manifest names no version.
	ReleaseFile string `json:"releaseFile,omitempty"`
	// ProgressVariable turns progress lines on when it is set to 1.
	ProgressVariable string `json:"progressVariable,omitempty"`
	// Fingerprint names, per harness, the plugin files whose bytes a harness's
	// own copy must match. A harness without an entry is checked on every file.
	Fingerprint map[string][]string `json:"fingerprint,omitempty"`
	// HookLauncher is the plugin file that starts a hook, with .cmd added on
	// Windows. Grok Build and CodeRight take hooks from a file of theirs, and
	// are left out for a product that names no hooks for them.
	HookLauncher   string      `json:"hookLauncher,omitempty"`
	GrokHooks      []HookEvent `json:"grokHooks,omitempty"`
	CodeRightHooks []HookEvent `json:"codeRightHooks,omitempty"`
	// CodexKeep are the plugin files an open Codex session goes on calling in the
	// folder of the release it started with.
	CodexKeep []string `json:"codexKeep,omitempty"`
	// DeadCodexHooks is a payload folder that no longer holds a program. Hooks in
	// Codex's user file that start one there are taken out at once.
	DeadCodexHooks string `json:"deadCodexHooks,omitempty"`
	// DeadMCPCommand is an argument pair of the product's program that no longer
	// exists; a Gemini MCP entry that uses it is taken out.
	DeadMCPCommand []string `json:"deadMcpCommand,omitempty"`
	// OldPlugins and OldHooks are the product's registrations from before this
	// one. They go only after the new registration reads back.
	OldPlugins []OldPlugin `json:"oldPlugins,omitempty"`
	OldHooks   []OldHook   `json:"oldHooks,omitempty"`
}

// HookEvent is one hook in a harness's own file: Name is what the launcher is
// given for Event.
type HookEvent struct {
	Event   string `json:"event"`
	Name    string `json:"name"`
	Matcher string `json:"matcher,omitempty"`
	Timeout int    `json:"timeout"`
}

var productName = regexp.MustCompile(`^[a-z0-9][a-z0-9-]*$`)

// ParseProduct reads a product description and refuses a field it does not know.
func ParseProduct(raw []byte) (Product, error) {
	var p Product
	dec := json.NewDecoder(strings.NewReader(string(raw)))
	dec.DisallowUnknownFields()
	if err := dec.Decode(&p); err != nil {
		return Product{}, fmt.Errorf("product description: %w", err)
	}
	return p, p.Check()
}

// Check refuses a description that could register or remove the wrong thing.
func (p Product) Check() error {
	for field, name := range map[string]string{"id": p.ID, "claudeMarketplace": p.ClaudeMarketplace, "codexMarketplace": p.CodexMarketplace} {
		if !productName.MatchString(name) {
			return fmt.Errorf("product %s %q: use lower-case letters, digits and hyphens", field, name)
		}
	}
	if p.DisplayName == "" {
		return fmt.Errorf("product %s has no displayName", p.ID)
	}
	for _, rel := range append([]string{p.PluginFolder, p.ReleaseFile, p.HookLauncher, p.DeadCodexHooks}, p.CodexKeep...) {
		if rel != "" && !filepath.IsLocal(filepath.FromSlash(rel)) {
			return fmt.Errorf("product %s: %q leaves the payload", p.ID, rel)
		}
	}
	if (len(p.GrokHooks) > 0 || len(p.CodeRightHooks) > 0) && p.HookLauncher == "" {
		return fmt.Errorf("product %s names hooks and no hookLauncher", p.ID)
	}
	if p.HookLauncher != "" && !strings.Contains(path.Base(p.HookLauncher), p.ID) {
		return fmt.Errorf("product %s: the name of hookLauncher %q must hold %q, because its hooks are found again by it", p.ID, p.HookLauncher, p.ID)
	}
	if len(p.DeadMCPCommand) != 0 && len(p.DeadMCPCommand) != 2 {
		return fmt.Errorf("product %s: deadMcpCommand is a pair of arguments", p.ID)
	}
	for _, id := range p.Harnesses {
		if !slices.ContainsFunc(p.Hosts(), func(s HostSpec) bool { return s.ID == id }) {
			return fmt.Errorf("product %s: harness %q is unknown, or needs hooks this product does not name", p.ID, id)
		}
	}
	for _, old := range p.OldPlugins {
		if err := old.check(p); err != nil {
			return err
		}
	}
	for _, old := range p.OldHooks {
		if err := old.check(p); err != nil {
			return err
		}
	}
	return nil
}

func (p Product) claudeKey() string { return p.ID + "@" + p.ClaudeMarketplace }
func (p Product) codexKey() string  { return p.ID + "@" + p.CodexMarketplace }

func (p Product) pluginFolder() string {
	if p.PluginFolder != "" {
		return filepath.FromSlash(p.PluginFolder)
	}
	return "plugin"
}
