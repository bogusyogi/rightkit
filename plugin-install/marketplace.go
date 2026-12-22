package plugininstall

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
)

type marketplaceFile struct {
	Name    string `json:"name"`
	Plugins []struct {
		Name string `json:"name"`
	} `json:"plugins"`
}

func (m marketplaceFile) names() []string {
	var names []string
	for _, p := range m.Plugins {
		names = append(names, p.Name)
	}
	return names
}

func readMarketplace(root, probe string) (marketplaceFile, error) {
	rel := ".claude-plugin/marketplace.json"
	if probe == ProbeCodexConfig {
		rel = ".agents/plugins/marketplace.json"
	}
	var m marketplaceFile
	raw, err := os.ReadFile(hostPath(root, rel))
	if err != nil {
		return m, err
	}
	if err := json.Unmarshal(raw, &m); err != nil {
		return m, fmt.Errorf("%s: %w", hostPath(root, rel), err)
	}
	return m, nil
}

// checkPayload refuses a payload whose marketplace is not the one the product
// describes: the harness would register another name than the one read back.
func checkPayload(specs []HostSpec, env HostEnv) error {
	for _, spec := range specs {
		if spec.Probe.Marketplace == "" {
			continue
		}
		m, err := readMarketplace(env.Current, spec.Probe.Kind)
		if os.IsNotExist(err) {
			continue // the harness itself says so
		}
		if err != nil {
			return err
		}
		if m.Name != spec.Probe.Marketplace || !slices.Contains(m.names(), env.Product.ID) {
			return fmt.Errorf("the payload's marketplace for %s is %q with plugins %v, not %q with %s", spec.DisplayName, m.Name, m.names(), spec.Probe.Marketplace, env.Product.ID)
		}
	}
	return nil
}

// marketplaceFolder is the folder a harness has under a marketplace name.
func marketplaceFolder(spec HostSpec, env HostEnv, name string) string {
	file := env.ConfigPath(spec.Probe.File)
	switch spec.Probe.Kind {
	case ProbeCodexConfig:
		raw, err := os.ReadFile(file)
		if err != nil {
			return ""
		}
		table, _ := tomlTableScan(string(raw), "marketplaces", name)
		return table["source"]
	case ProbeClaudePlugins:
		raw, err := os.ReadFile(filepath.Join(filepath.Dir(file), "known_marketplaces.json"))
		if err != nil {
			return ""
		}
		var doc map[string]struct {
			InstallLocation string `json:"installLocation"`
		}
		if json.Unmarshal(raw, &doc) != nil {
			return ""
		}
		return doc[name].InstallLocation
	}
	return ""
}

// marketplaceConflict reports a marketplace name that is registered for another
// folder with plugins of others in it. To register or remove the name would take
// those out.
func marketplaceConflict(spec HostSpec, env HostEnv) string {
	name := spec.Probe.Marketplace
	if name == "" {
		return ""
	}
	folder := marketplaceFolder(spec, env, name)
	if folder == "" || hostSamePath(folder, env.Current) {
		return ""
	}
	if !filepath.IsAbs(folder) {
		return fmt.Sprintf("take the marketplace %s out in %s if %s alone uses it: the name is registered from %s, and what else comes from there cannot be read here", name, spec.DisplayName, env.Product.DisplayName, folder)
	}
	there, err := readMarketplace(folder, spec.Probe.Kind)
	if err != nil && !os.IsNotExist(err) {
		return fmt.Sprintf("the marketplace name %s belongs to %s, whose plugins cannot be read: %v", name, folder, err)
	}
	names := there.names()
	for _, r := range registeredPlugins(spec, env) {
		if plugin, ok := strings.CutSuffix(r.key, "@"+name); ok {
			names = append(names, plugin)
		}
	}
	own, _ := readMarketplace(env.Current, spec.Probe.Kind)
	others := slices.DeleteFunc(names, func(plugin string) bool {
		return plugin == env.Product.ID || slices.Contains(own.names(), plugin)
	})
	if len(others) == 0 {
		return ""
	}
	return fmt.Sprintf("the marketplace name %s belongs to %s, which has %v; %s needs a name of its own", name, folder, others, env.Product.DisplayName)
}
