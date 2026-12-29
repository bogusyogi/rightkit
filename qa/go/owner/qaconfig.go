package owner

import (
	"encoding/json"
	"os"
	"path/filepath"
	"runtime"
	"strings"

	"github.com/bogusyogi/rightkit/qa/go/internal/manifesttoml"
)

// LoadQaConfig is QaConfig::load: read and parse rightkit-qa.toml. The installed-app guard needs
// no process-wide declaration in Go: pass cfg.InstalledProductDirs() to the launch.
func LoadQaConfig(path string) (QaConfig, error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return QaConfig{}, errf("cannot read %s: %v", path, err)
	}
	return ParseQaConfig(string(b), path)
}

var qaTiers = []string{"fast", "local-models", "paid"}

func tomlStr(m map[string]any, key string) (string, bool, error) {
	v, ok := m[key]
	if !ok {
		return "", false, nil
	}
	s, isStr := v.(string)
	if !isStr {
		return "", true, errf("%s must be a string", key)
	}
	return s, true, nil
}

func tomlStrList(m map[string]any, key string) ([]string, bool, error) {
	v, ok := m[key]
	if !ok {
		return nil, false, nil
	}
	arr, isArr := v.([]any)
	if !isArr {
		return nil, true, errf("%s must be an array of strings", key)
	}
	out := make([]string, 0, len(arr))
	for _, e := range arr {
		s, isStr := e.(string)
		if !isStr {
			return nil, true, errf("%s must be an array of strings", key)
		}
		out = append(out, s)
	}
	return out, true, nil
}

func tomlTable(m map[string]any, key string) (map[string]any, error) {
	v, ok := m[key]
	if !ok {
		return nil, nil
	}
	t, isMap := v.(map[string]any)
	if !isMap {
		return nil, errf("%s must be a table", key)
	}
	return t, nil
}

func tomlBool(m map[string]any, key string) (bool, error) {
	v, ok := m[key]
	if !ok {
		return false, nil
	}
	b, isBool := v.(bool)
	if !isBool {
		return false, errf("%s must be true or false", key)
	}
	return b, nil
}

func validateTierList(list string) error {
	for _, t := range strings.Split(list, ",") {
		t = strings.TrimSpace(t)
		ok := t == "all"
		for _, k := range qaTiers {
			ok = ok || t == k
		}
		if !ok {
			return errf("unknown tier '%s' (fast|local-models|paid|all)", t)
		}
	}
	return nil
}

func validateEnvKeys(keys []string) error {
	for _, key := range keys {
		wellFormed := key != "" && !(key[0] >= '0' && key[0] <= '9')
		for i := 0; i < len(key); i++ {
			c := key[i]
			if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '_') {
				wellFormed = false
			}
		}
		if !wellFormed {
			return errf("[ui] env_keys: %q is not an environment variable name (ASCII letters, digits and '_', not starting with a digit)", key)
		}
		if KeyNamesCredential(key) {
			return errf("[ui] env_keys: %s names a credential; secrets are never passed to a launched app through its command line or environment", key)
		}
	}
	return nil
}

var snapshotKeys = map[string]bool{
	"app_name": true, "flat": true, "include_cache": true, "extra_paths": true, "exclude": true,
	"process_names": true, "credentials": true, "credential_owner_required": true,
	"suite_shared": true, "app_identifier": true, "android": true,
}

func absoluteOrHome(p string) bool {
	return filepath.IsAbs(p) || strings.HasPrefix(p, "~/") || strings.HasPrefix(p, `~\`)
}

// parseSnapshot is SnapshotConfig deserialisation plus validate(): unknown keys are refused.
func parseSnapshot(s map[string]any) (appName string, procs []string, err error) {
	for k := range s {
		if !snapshotKeys[k] {
			return "", nil, errf("[snapshot] has an unknown key `%s`", k)
		}
	}
	name, _, err := tomlStr(s, "app_name")
	if err != nil {
		return "", nil, err
	}
	extra, _, err := tomlStrList(s, "extra_paths")
	if err != nil {
		return "", nil, err
	}
	excl, _, err := tomlStrList(s, "exclude")
	if err != nil {
		return "", nil, err
	}
	procs, _, err = tomlStrList(s, "process_names")
	if err != nil {
		return "", nil, err
	}
	shared, err := tomlBool(s, "suite_shared")
	if err != nil {
		return "", nil, err
	}
	ownerReq, err := tomlBool(s, "credential_owner_required")
	if err != nil {
		return "", nil, err
	}
	for _, k := range []string{"flat", "include_cache"} {
		if _, err := tomlBool(s, k); err != nil {
			return "", nil, err
		}
	}
	var creds []any
	if v, ok := s["credentials"]; ok {
		creds, ok = v.([]any)
		if !ok {
			return "", nil, errf("[[snapshot.credentials]] must be an array of tables")
		}
	}
	_, hasAndroid := s["android"]
	if ownerReq && len(creds) == 0 {
		return "", nil, errf("[snapshot].credential_owner_required needs [[snapshot.credentials]]")
	}
	hostRoots := strings.TrimSpace(name) != "" || len(extra) > 0 || shared
	if !hostRoots && !hasAndroid {
		return "", nil, errf("[snapshot] needs app_name, extra_paths, suite_shared or android: it names no data")
	}
	anyName := false
	for _, n := range procs {
		if strings.TrimSpace(n) != "" {
			anyName = true
		}
	}
	if hostRoots && !anyName {
		return "", nil, errf("[snapshot].process_names is required: the run refuses to start while the app runs, and cannot know which processes are the app")
	}
	for _, p := range extra {
		if !absoluteOrHome(p) {
			return "", nil, errf("[snapshot].extra_paths entry %q is neither absolute nor home-relative (~/...)", p)
		}
	}
	for _, p := range excl {
		if !absoluteOrHome(p) {
			return "", nil, errf("[snapshot].exclude entry %q is neither absolute nor home-relative (~/...)", p)
		}
	}
	if id, ok, err := tomlStr(s, "app_identifier"); err != nil {
		return "", nil, err
	} else if ok {
		t := strings.TrimSpace(id)
		one := t != "" && t != "." && t != ".."
		for i := 0; i < len(t); i++ {
			c := t[i]
			if !(c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '.' || c == '-' || c == '_') {
				one = false
			}
		}
		if !one || len(t) > 128 || t != id {
			return "", nil, errf("[snapshot].app_identifier must be the app's bundle identifier, one folder name of letters, digits, dots, dashes and underscores")
		}
	}
	for _, c := range creds {
		ct, ok := c.(map[string]any)
		if !ok {
			return "", nil, errf("[[snapshot.credentials]] must be an array of tables")
		}
		svc, _, err := tomlStr(ct, "service")
		if err != nil {
			return "", nil, err
		}
		accts, _, err := tomlStrList(ct, "accounts")
		if err != nil {
			return "", nil, err
		}
		if strings.TrimSpace(svc) == "" || len(accts) == 0 {
			return "", nil, errf("[[snapshot.credentials]] needs a service and at least one account")
		}
	}
	return name, procs, nil
}

// ParseQaConfig is QaConfig::parse for the keys an owner launch reads, with the Rust checks:
// `app` a lowercase app key, a non-empty `ui.window_label`, `ui.mode` one of hidden, background or
// visible, `ui.env_keys` plain non-credential names, `default_tier` a known tier list, and a
// `[snapshot]` that validates (unknown keys refused, `process_names` required). Sections of the
// file that no owner launch reads ([engine], [host], [run_tests], [audio], [lock], [plugin],
// `scenarios`, `[env]`) are parsed as TOML but not validated.
func ParseQaConfig(text, path string) (QaConfig, error) {
	doc, err := manifesttoml.Parse(text)
	if err != nil {
		return QaConfig{}, &Error{Msg: err.Error(), Cause: err}
	}
	app, found, err := tomlStr(doc, "app")
	if err != nil {
		return QaConfig{}, err
	}
	app = strings.TrimSpace(app)
	if !found || app == "" {
		return QaConfig{}, errf("app is required")
	}
	okApp := app[0] >= 'a' && app[0] <= 'z'
	for i := 0; i < len(app); i++ {
		c := app[i]
		if !(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-') {
			okApp = false
		}
	}
	if !okApp {
		return QaConfig{}, errf("app must be a lowercase app key")
	}
	rel, has, err := tomlStr(doc, "app_root")
	if err != nil {
		return QaConfig{}, err
	}
	if !has {
		rel = "."
	}
	if strings.TrimSpace(rel) == "" {
		return QaConfig{}, errf("app_root is required")
	}
	appRoot := filepath.Join(filepath.Dir(path), strings.TrimSpace(rel))
	if abs, err := filepath.Abs(appRoot); err == nil {
		appRoot = abs
	}
	if resolved, err := filepath.EvalSymlinks(appRoot); err == nil {
		appRoot = plainPathText(resolved)
	}
	ui, err := tomlTable(doc, "ui")
	if err != nil {
		return QaConfig{}, err
	}
	if ui == nil {
		ui = map[string]any{}
	}
	label, has, err := tomlStr(ui, "window_label")
	if err != nil {
		return QaConfig{}, err
	}
	if !has {
		label = "main"
	}
	if strings.TrimSpace(label) == "" {
		return QaConfig{}, errf("ui.window_label is required")
	}
	mode, has, err := tomlStr(ui, "mode")
	if err != nil {
		return QaConfig{}, err
	}
	if !has {
		mode = "hidden"
	}
	if mode != "hidden" && mode != "background" && mode != "visible" {
		return QaConfig{}, errf("unknown ui mode '%s' (hidden|background|visible)", mode)
	}
	door, has, err := tomlStr(ui, "door")
	if err != nil {
		return QaConfig{}, err
	}
	if !has {
		door = "service"
	}
	envKeys, _, err := tomlStrList(ui, "env_keys")
	if err != nil {
		return QaConfig{}, err
	}
	if err := validateEnvKeys(envKeys); err != nil {
		return QaConfig{}, err
	}
	focus, err := tomlBool(ui, "focus")
	if err != nil {
		return QaConfig{}, err
	}
	tier, has, err := tomlStr(doc, "default_tier")
	if err != nil {
		return QaConfig{}, err
	}
	if !has {
		tier = "fast"
	}
	if err := validateTierList(tier); err != nil {
		return QaConfig{}, err
	}
	var startup uint64
	if v, ok := ui["startup_timeout_s"]; ok {
		n, isInt := v.(int64)
		if !isInt || n < 0 {
			return QaConfig{}, errf("ui.startup_timeout_s must be a non-negative integer")
		}
		startup = uint64(n)
	}
	binaries := map[string]string{}
	if bt, err := tomlTable(ui, "binaries"); err != nil {
		return QaConfig{}, err
	} else if bt != nil {
		for k, v := range bt {
			s, isStr := v.(string)
			if !isStr {
				return QaConfig{}, errf("ui.binaries.%s must be a string", k)
			}
			switch k {
			case "darwin", "macos":
				binaries["darwin"] = s
			case "windows", "win32":
				binaries["windows"] = s
			case "linux":
				binaries["linux"] = s
			default:
				return QaConfig{}, errf("ui.binaries has an unknown platform `%s`", k)
			}
		}
	}
	dirs, explicit, err := tomlStrList(ui, "installed_dirs")
	if err != nil {
		return QaConfig{}, err
	}
	if !explicit {
		dirs = nil
		for _, rel := range []string{"src-tauri/tauri.conf.json", "tauri.conf.json"} {
			if name := productNameOf(filepath.Join(appRoot, filepath.FromSlash(rel))); name != "" {
				dirs = []string{name}
				break
			}
		}
	}
	cfg := QaConfig{
		App: app, InstalledDirs: dirs, WindowLabel: strings.TrimSpace(label), StartupTimeoutS: startup,
		AppRoot: appRoot, ConfigPath: path, Mode: mode, Door: door, EnvKeys: envKeys,
		UIBinaries: binaries, Focus: focus, DefaultTier: tier,
	}
	snap, err := tomlTable(doc, "snapshot")
	if err != nil {
		return QaConfig{}, err
	}
	if snap != nil {
		name, procs, err := parseSnapshot(snap)
		if err != nil {
			return QaConfig{}, err
		}
		cfg.HasSnapshot = true
		cfg.SnapshotAppName = name
		built := buildSnapshotConfig(snap)
		cfg.Snapshot = &built
		for _, n := range procs {
			cfg.SnapshotProcessNames = append(cfg.SnapshotProcessNames, strings.TrimSpace(n))
		}
	}
	if eng, err := tomlTable(doc, "engine"); err != nil {
		return QaConfig{}, err
	} else if eng != nil {
		for _, k := range []string{"data_dir_env", "data_dir_arg", "forbidden_args"} {
			if _, bad := eng[k]; bad {
				return QaConfig{}, errf("[engine] data_dir_env, data_dir_arg and forbidden_args were removed (rightkit#1437): QA runs on the owner's real data, protected by [snapshot]; delete them")
			}
		}
	}
	return cfg, nil
}

// UIBinary is QaConfig::ui_binary: the [ui] binaries entry of this platform joined to the app
// root; "" when none is named.
func (c QaConfig) UIBinary() string {
	key := runtime.GOOS
	rel, ok := c.UIBinaries[key]
	if !ok || rel == "" {
		return ""
	}
	return filepath.Join(c.AppRoot, filepath.FromSlash(rel))
}

// productNameOf is product_name_of: the non-empty productName of a Tauri config file, "" when it
// cannot be read or parsed or names no product. A leading byte-order mark is skipped.
func productNameOf(path string) string {
	b, err := os.ReadFile(path)
	if err != nil {
		return ""
	}
	var doc struct {
		ProductName any `json:"productName"`
	}
	if err := json.Unmarshal([]byte(strings.TrimPrefix(string(b), "\ufeff")), &doc); err != nil {
		return ""
	}
	s, ok := doc.ProductName.(string)
	if !ok {
		return ""
	}
	return strings.TrimSpace(s)
}
