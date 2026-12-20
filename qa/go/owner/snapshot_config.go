package owner

import (
	"path/filepath"
	"strings"
)

// SnapshotCredentialSet is one [[snapshot.credentials]] table. The Go snapshot does not read the
// OS credential store: ArmSnapshot refuses a config that declares one (see PARITY.md).
type SnapshotCredentialSet struct {
	Service       string
	Accounts      []string
	WindowsTarget string
	WindowsPrefix string
}

// SnapshotConfig is config.rs SnapshotConfig: the [snapshot] table of rightkit-qa.toml.
type SnapshotConfig struct {
	// AppName is the installed folder name under the suite organisation folder; "" = none.
	AppName string
	// Flat resolves <base>/<name> without the organisation folder.
	Flat         bool
	IncludeCache bool
	// ExtraPaths are further folders or files: absolute, or ~/... under the account home.
	ExtraPaths []string
	// Exclude are paths inside a snapshotted folder that are neither copied nor restored.
	Exclude []string
	// ProcessNames are the image names whose presence refuses the snapshot.
	ProcessNames            []string
	Credentials             []SnapshotCredentialSet
	CredentialOwnerRequired bool
	// SuiteShared adds the suite shared folder (Orthic Labs/shared).
	SuiteShared bool
	// AppIdentifier is the bundle identifier ("" = none).
	AppIdentifier string
	// HasAndroid says [snapshot.android] is declared.
	HasAndroid bool
}

func blankAll(names []string) bool {
	for _, n := range names {
		if strings.TrimSpace(n) != "" {
			return false
		}
	}
	return true
}

func homeRelative(p string) bool { return strings.HasPrefix(p, "~/") || strings.HasPrefix(p, `~\`) }

// Validate is SnapshotConfig::validate (Android's own validation is not ported: ArmSnapshot
// refuses an Android snapshot).
func (c SnapshotConfig) Validate() error {
	if c.CredentialOwnerRequired && len(c.Credentials) == 0 {
		return errf("[snapshot].credential_owner_required needs [[snapshot.credentials]]")
	}
	named := strings.TrimSpace(c.AppName) != ""
	hostRoots := named || len(c.ExtraPaths) > 0 || c.SuiteShared
	if !hostRoots && !c.HasAndroid {
		return errf("[snapshot] needs app_name, extra_paths, suite_shared or android: it names no data")
	}
	if hostRoots && blankAll(c.ProcessNames) {
		return errf("[snapshot].process_names is required: the run refuses to start while the app runs, and cannot know which processes are the app")
	}
	for _, p := range c.ExtraPaths {
		if !filepath.IsAbs(p) && !homeRelative(p) {
			return errf("[snapshot].extra_paths entry %q is neither absolute nor home-relative (~/...)", p)
		}
	}
	for _, p := range c.Exclude {
		if !filepath.IsAbs(p) && !homeRelative(p) {
			return errf("[snapshot].exclude entry %q is neither absolute nor home-relative (~/...)", p)
		}
	}
	if c.AppIdentifier != "" {
		t := strings.TrimSpace(c.AppIdentifier)
		one := t != "" && t != "." && t != ".."
		for i := 0; i < len(t); i++ {
			b := t[i]
			if !(b >= 'a' && b <= 'z' || b >= 'A' && b <= 'Z' || b >= '0' && b <= '9' || b == '.' || b == '-' || b == '_') {
				one = false
			}
		}
		if !one || len(t) > 128 || t != c.AppIdentifier {
			return errf("[snapshot].app_identifier must be the app's bundle identifier, one folder name of letters, digits, dots, dashes and underscores")
		}
	}
	for _, cs := range c.Credentials {
		if strings.TrimSpace(cs.Service) == "" || len(cs.Accounts) == 0 {
			return errf("[[snapshot.credentials]] needs a service and at least one account")
		}
	}
	return nil
}

// buildSnapshotConfig reads a [snapshot] table that parseSnapshot has already validated.
func buildSnapshotConfig(s map[string]any) SnapshotConfig {
	var c SnapshotConfig
	c.AppName, _, _ = tomlStr(s, "app_name")
	c.AppIdentifier, _, _ = tomlStr(s, "app_identifier")
	c.Flat, _ = tomlBool(s, "flat")
	c.IncludeCache, _ = tomlBool(s, "include_cache")
	c.SuiteShared, _ = tomlBool(s, "suite_shared")
	c.CredentialOwnerRequired, _ = tomlBool(s, "credential_owner_required")
	c.ExtraPaths, _, _ = tomlStrList(s, "extra_paths")
	c.Exclude, _, _ = tomlStrList(s, "exclude")
	c.ProcessNames, _, _ = tomlStrList(s, "process_names")
	_, c.HasAndroid = s["android"]
	if list, ok := s["credentials"].([]any); ok {
		for _, e := range list {
			t, ok := e.(map[string]any)
			if !ok {
				continue
			}
			var cs SnapshotCredentialSet
			cs.Service, _, _ = tomlStr(t, "service")
			cs.Accounts, _, _ = tomlStrList(t, "accounts")
			cs.WindowsTarget, _, _ = tomlStr(t, "windows_target")
			cs.WindowsPrefix, _, _ = tomlStr(t, "windows_prefix")
			c.Credentials = append(c.Credentials, cs)
		}
	}
	return c
}

// RequireSnapshot is QaConfig::require_snapshot: the [snapshot] of this config, or an error that
// names the config to add.
func (c QaConfig) RequireSnapshot() (SnapshotConfig, error) {
	if c.Snapshot == nil {
		return SnapshotConfig{}, errf("%s has no [snapshot]: QA runs on the owner's real data and must snapshot and restore it. Add to the config:\n[snapshot]\napp_name = \"<the installed folder name>\"\nprocess_names = [\"<the app's process name>\"]\n(plus [[snapshot.credentials]] for the app's keychain items); see the README, \"Snapshot and restore of the real data\".", c.ConfigPath)
	}
	return *c.Snapshot, nil
}
