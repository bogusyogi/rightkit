package journeys

import (
	"fmt"
	"slices"
	"strings"
)

func listed(value any, field string, allowed ...string) (string, error) {
	text, ok := value.(string)
	if !ok || !slices.Contains(allowed, text) {
		return "", fmt.Errorf("unknown %s %v", field, value)
	}
	return text, nil
}

func names(value any, field string) ([]string, error) {
	list, ok := value.([]any)
	if !ok {
		return nil, fmt.Errorf("%s must be a list", field)
	}
	var result []string
	for _, entry := range list {
		name, ok := entry.(string)
		if !ok || !idForm.MatchString(name) || slices.Contains(result, name) {
			return nil, fmt.Errorf("bad or repeated %s entry %v", field, entry)
		}
		result = append(result, name)
	}
	return result, nil
}

func (j *Journey) readPolicy(table map[string]any) error {
	for key, value := range table {
		var err error
		switch key {
		case "id", "title", "platforms", "go", "state":
		case "surface":
			j.Surface, err = listed(value, key, "dev", "engine", "native", "mobile", "web", "package", "sdk")
		case "tier":
			j.Tier, err = listed(value, key, "fast", "full", "slow")
		case "class":
			j.Class, err = listed(value, key, "core", "external", "physical", "manual")
		case "tokens":
			j.Tokens, err = names(value, key)
			if err != nil {
				return err
			}
			for _, name := range j.Tokens {
				if _, err = listed(name, "token", "gui-session", "focus", "clipboard", "credentials", "account", "device", "database", "network", "media", "microphone", "profile"); err != nil {
					return err
				}
			}
			slices.Sort(j.Tokens)
		case "release_critical":
			var ok bool
			j.ReleaseCritical, ok = value.(bool)
			if !ok {
				return fmt.Errorf("release_critical must be boolean")
			}
		case "batch":
			j.Batch, _ = value.(string)
			if !idForm.MatchString(j.Batch) {
				return fmt.Errorf("batch must be a name")
			}
		case "reset":
			j.Reset, err = listed(value, key, "read-only", "verified", "restart")
		case "members":
			j.Members, err = names(value, key)
			if len(j.Members) == 0 {
				return fmt.Errorf("a group must name at least one leaf")
			}
		default:
			return fmt.Errorf("unsupported journey key %q", key)
		}
		if err != nil {
			return err
		}
	}
	// A single desktop case needs the same supervision and cleanup proof
	// as a shared batch. No implicit unmanaged launch is permitted.
	if j.Surface == "dev" && !j.Declared && j.Reset == "" {
		return fmt.Errorf("a desktop journey requires a managed batch with a verified reset or restart")
	}
	if (j.Batch == "") != (j.Reset == "") {
		return fmt.Errorf("a batch must name its reset policy")
	}
	if j.Batch != "" && (j.Surface == "" || table["go"] == nil || j.Declared || (slices.Contains(j.Tokens, "focus") && j.Surface != "native") || j.Class == "external" || j.Class == "physical" || j.Class == "manual") {
		return fmt.Errorf("a batch needs a compatible, runnable surface, headless unless it is native")
	}
	if (j.Reset == "verified" || j.Reset == "restart") && !slices.Contains([]string{"dev", "native"}, j.Surface) {
		return fmt.Errorf("a verified reset or restart needs a dev session")
	}
	if j.Reset == "read-only" && !slices.Contains([]string{"engine", "package", "sdk"}, j.Surface) {
		return fmt.Errorf("read-only batches are for engine, package and SDK probes")
	}
	if len(j.Members) > 0 && (j.Declared || j.Surface != "" || len(j.Tokens) > 0 || j.Batch != "" || j.Class != "") {
		return fmt.Errorf("a group only selects its members")
	}
	return nil
}

func (m *Manifest) validateMappings() error {
	byID := map[string]Journey{}
	mapped := map[string]string{}
	folders := map[string]string{}
	for _, j := range m.Journeys {
		byID[j.ID] = j
		if j.Go == nil {
			continue
		}
		for _, os := range j.Platforms {
			key := os + "/" + j.Go.Output
			if os == "windows" {
				key = strings.ToLower(key)
			}
			if dir, exists := folders[key]; exists && dir != j.Go.Dir {
				return fmt.Errorf("program %s maps to two package folders", key)
			}
			folders[key] = j.Go.Dir
			for _, test := range j.Go.Tests {
				name := key + "/" + test
				if other := mapped[name]; other != "" {
					return fmt.Errorf("%s and %s both name %s", other, j.ID, name)
				}
				mapped[name] = j.ID
			}
		}
	}
	for _, j := range m.Journeys {
		for _, id := range j.Members {
			leaf, ok := byID[id]
			if !ok || leaf.Declared || leaf.Go == nil || len(leaf.Members) != 0 {
				return fmt.Errorf("%s: %s is not a runnable leaf", j.ID, id)
			}
			for _, os := range j.Platforms {
				if !slices.Contains(leaf.Platforms, os) {
					return fmt.Errorf("%s: %s is not for %s", j.ID, id, os)
				}
			}
		}
	}
	return nil
}

// Select expands a group to its runnable leaves once. The default never opts
// into a foreground surface, a physical device or an external action.
func (m *Manifest) Select(ids []string, platform string) ([]Journey, error) {
	var picked []Journey
	byID := map[string]Journey{}
	for _, j := range m.Journeys {
		byID[j.ID] = j
		if len(ids) == 0 && !j.Declared && len(j.Members) == 0 && slices.Contains(j.Platforms, platform) &&
			!slices.Contains(j.Tokens, "focus") && !slices.Contains([]string{"external", "manual", "physical"}, j.Class) {
			picked = append(picked, j)
		}
	}
	seen := map[string]bool{}
	for i, id := range ids {
		j, ok := byID[id]
		switch {
		case slices.Contains(ids[:i], id):
			return nil, fmt.Errorf("journey %s is asked for twice", id)
		case !ok:
			return nil, fmt.Errorf("journey %s is not in journeys.toml", id)
		case j.Declared:
			return nil, fmt.Errorf("journey %s is only declared: there is nothing to run", id)
		case !slices.Contains(j.Platforms, platform):
			return nil, fmt.Errorf("journey %s is not for %s", id, platform)
		}
		members := j.Members
		if len(members) == 0 {
			members = []string{id}
		}
		for _, member := range members {
			if seen[member] {
				return nil, fmt.Errorf("journey %s is selected twice", member)
			}
			seen[member] = true
			picked = append(picked, byID[member])
		}
	}
	if len(picked) == 0 {
		return nil, fmt.Errorf("no journey can run on %s", platform)
	}
	return picked, nil
}
