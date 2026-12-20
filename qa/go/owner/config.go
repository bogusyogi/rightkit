package owner

import (
	"os"
	"path/filepath"
	"strings"
	"time"
)

// StateSetting is one key a StateSeed forces.
type StateSetting struct {
	Key   string
	Value any
}

// StateSeed is one JSON state file the harness forces to known values before every launch
// (live_app.rs StateSeed). The seeding itself is not ported; the type carries the declaration.
type StateSeed struct {
	File string
	Set  []StateSetting
}

// LiveAppConfig is everything a live-app journey needs from the host app (live_app.rs
// LiveAppConfig).
type LiveAppConfig struct {
	// App is the app's key: names the harness, the workspace and the snapshot marker's owner.
	App string
	// Root is the app's repository root: where rightkit-qa.toml and the settings file are found.
	Root string
	// BinarySetting is the settings key (or environment variable) naming the binary to test.
	BinarySetting string
	// DefaultBinary is tested when the setting is absent.
	DefaultBinary string
	// LockPath is the run-lock directory (one real app instance at a time on this machine).
	LockPath    string
	LockTimeout time.Duration
	// DataAppName is the name the app's per-user data folder resolves from.
	DataAppName string
	// QAConfig is the QA config path relative to Root; default rightkit-qa.toml.
	QAConfig     string
	SettingsFile string
	ExtraRoots   []string
	StateSeeds   []StateSeed
	// Env is passed to every launch.
	Env []EnvPair
	// Label is the process label recorded by the launch tracker.
	Label string
	// StartupTimeout is how long the launch waits for the control server.
	StartupTimeout time.Duration
	// ReadyJS is the JS body that says the shell rendered (the owner door has no script order;
	// kept for the declaration).
	ReadyJS string
	// UIWait is the default wait for UI state to appear.
	UIWait time.Duration
	// KeepEvidenceEnv names the variable that, set to 1, keeps each run's evidence.
	KeepEvidenceEnv string
}

// NewLiveAppConfig is LiveAppConfig::new: neutral defaults (rightkit-qa.toml, settings.json, a
// 60 minute lock wait, a 60 second startup wait, a 30 second UI wait and RIGHTKIT_QA_NATIVE=1 in
// the launch environment).
func NewLiveAppConfig(app, root, binarySetting, defaultBinary, dataAppName string) LiveAppConfig {
	return LiveAppConfig{
		App:            app,
		Root:           root,
		BinarySetting:  binarySetting,
		DefaultBinary:  defaultBinary,
		LockPath:       filepath.Join(os.TempDir(), app+"-native-e2e.lock"),
		LockTimeout:    60 * time.Minute,
		DataAppName:    dataAppName,
		QAConfig:       "rightkit-qa.toml",
		SettingsFile:   "settings.json",
		Env:            []EnvPair{{"RIGHTKIT_QA_NATIVE", "1"}},
		Label:          app,
		StartupTimeout: 60 * time.Second,
		ReadyJS:        "return document.readyState === 'complete'",
		UIWait:         30 * time.Second,
	}
}

// AppBinary is LiveAppConfig::app_binary: the scenario's setting BinarySetting (environment
// first, then the settings), else DefaultBinary.
func (c LiveAppConfig) AppBinary(sc *Scenario) string {
	if v, ok := sc.Setting(c.BinarySetting); ok {
		return v
	}
	return c.DefaultBinary
}

// AppRootFrom is live_app::app_root_from: the parent of dir (a crate's manifest directory),
// made absolute with symlinks resolved, in the plain (non-\\?\) form.
func AppRootFrom(dir string) (string, error) {
	abs, err := filepath.Abs(filepath.Join(dir, ".."))
	if err != nil {
		return "", err
	}
	resolved, err := filepath.EvalSymlinks(abs)
	if err != nil {
		return "", err
	}
	return strings.TrimPrefix(resolved, `\\?\`), nil
}

// QaConfig is the slice of rightkit-qa.toml an owner launch reads. LoadQaConfig reads it from the
// file; a caller may also fill the struct by hand.
type QaConfig struct {
	App string
	// InstalledDirs is [ui] installed_dirs, or the product name of the Tauri config.
	InstalledDirs []string
	// WindowLabel is [ui] window_label.
	WindowLabel string
	// StartupTimeoutS is [ui] startup_timeout_s; 0 = unset.
	StartupTimeoutS uint64
	// HasSnapshot says [snapshot] is declared; SnapshotProcessNames are its process_names.
	HasSnapshot          bool
	SnapshotProcessNames []string

	// The fields below are filled by LoadQaConfig / ParseQaConfig (qaconfig.go); a caller that
	// builds the struct by hand may leave them zero.
	//
	// AppRoot is the absolute app root (the file's directory joined with `app_root`); ConfigPath
	// the file that was read; Mode, Door, EnvKeys, Focus are [ui] mode, door, env_keys, focus;
	// UIBinaries is [ui] binaries by platform (darwin, windows, linux); DefaultTier is
	// default_tier; SnapshotAppName is [snapshot] app_name.
	AppRoot         string
	ConfigPath      string
	Mode            string
	Door            string
	EnvKeys         []string
	Focus           bool
	UIBinaries      map[string]string
	DefaultTier     string
	SnapshotAppName string
	// Snapshot is the whole [snapshot] table (nil when not declared); see RequireSnapshot.
	Snapshot *SnapshotConfig
}

// InstalledProductDirs is QaConfig::installed_product_dirs.
func (c QaConfig) InstalledProductDirs() []string {
	return append([]string(nil), c.InstalledDirs...)
}

// LaunchFromConfig is the part of OwnerLaunch::from_config that does not search for the
// installed binary: the caller names binary.
func LaunchFromConfig(cfg QaConfig, binary, runDir string) OwnerLaunch {
	spec := NewOwnerLaunch(cfg.App, binary, runDir)
	spec.ProductDirs = cfg.InstalledProductDirs()
	if w := strings.TrimSpace(cfg.WindowLabel); w != "" {
		spec.WindowLabel = w
	}
	if cfg.StartupTimeoutS > 0 {
		spec.StartupTimeout = time.Duration(cfg.StartupTimeoutS) * time.Second
	}
	return spec
}
