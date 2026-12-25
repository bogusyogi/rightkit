//! Launch at login. Base: CodeRight `os_shell/autostart` (Linux XDG `.desktop`, Windows HKCU Run
//! through `reg.exe` with no console), plus the macOS LaunchAgent the donor lacked (HeardRight's
//! `login_launch` covered it only for its own bundle). The login launch receives
//! [`AutostartOptions::args`] (default `--background`), so it never starts a second engine.
//!
//! Migration. Earlier builds used `tauri-plugin-autostart`, which `auto-launch` writes under the
//! package name: `~/Library/LaunchAgents/<name>.plist` on macOS, the HKCU Run value `<name>` on
//! Windows, and `~/.config/autostart/<name>.desktop` elsewhere. [`migrate_plugin_entry`] enables the
//! shell's entry and removes that one, so an upgraded user never has two login items.
//!
//! The exact legacy names are [`LegacyAutostartNames`]. Read from `tauri-plugin-autostart` 2.5.1
//! (`src/lib.rs`), `auto-launch` 0.5.0 (`src/{windows,macos,linux}.rs`) and `tauri-codegen` 2.6.3
//! (`src/context.rs`), the versions HeardRight's lockfile pins for the first two. The entry name is
//! the plugin's `app_name` if the app set one, otherwise `PackageInfo::name`, which Tauri fills with
//! `tauri.conf.json` `productName` when present and the Cargo package name otherwise. For HeardRight
//! (`productName` `HeardRight`) that is `HeardRight`: the Windows Run value `HeardRight`, the macOS
//! LaunchAgent label `HeardRight` at `~/Library/LaunchAgents/HeardRight.plist`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
#[cfg(not(windows))]
use std::fs;

use crate::login_item::{self, LoginItemStatus};

pub const BACKGROUND_ARG: &str = "--background";

/// macOS: how the login entry is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MacosBackend {
    /// A LaunchAgent plist under `~/Library/LaunchAgents` (the 0.3.0 behaviour; the default). Carries
    /// [`AutostartOptions::args`] and `LowPriorityIO`, but macOS 13+ lists it as a legacy background item.
    #[default]
    LaunchAgent,
    /// `SMAppService.mainApp` (macOS 13+, see [`crate::login_item`]): a named item in System Settings >
    /// General > Login Items, with a `requiresApproval` state. It needs a signed `.app` bundle and
    /// carries no launch arguments and no `LowPriorityIO` (the app detects a login launch itself and
    /// calls [`crate::login_item::set_background_io`]), so [`AutostartOptions::args`] and
    /// [`AutostartOptions::low_priority_io`] are ignored. Where `SMAppService` is not usable (macOS
    /// 12 or older, an executable outside a bundle, or a redirected `RIGHTKIT_SHELL_HOME` /
    /// [`AutostartOptions::config_home`]) the shell falls back to the LaunchAgent. Enabling or
    /// disabling removes the shell's old LaunchAgent plist, and [`migrate_launch_agent`] moves an
    /// existing one over at startup.
    ServiceManagement,
}

/// How the login entry launches the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutostartOptions {
    /// Arguments the login launch receives. Default: `["--background"]`.
    pub args: Vec<String>,
    /// macOS LaunchAgent `LowPriorityIO`: yields the disk during the login storm (Spotlight,
    /// Gatekeeper). Ignored elsewhere. Default: off.
    pub low_priority_io: bool,
    /// Remove the entry `tauri-plugin-autostart` wrote, whenever this shell enables or disables login
    /// launch, so an upgraded user never has two login items. Default: off.
    pub migrate_from_plugin_entry: bool,
    /// Linux: written as `StartupWMClass` in the desktop entry so the shell matches the app's window
    /// class. `None` (the default) writes no such key. A value with control characters is ignored.
    pub startup_wm_class: Option<String>,
    /// Where the per-user config lives, instead of the environment (`RIGHTKIT_SHELL_HOME`,
    /// `XDG_CONFIG_HOME`, `HOME`). Linux: the XDG config directory, so the entry is
    /// `<config_home>/autostart/<id>.desktop`. macOS: the home directory, so the entry is
    /// `<config_home>/Library/LaunchAgents/<id>.autostart.plist`. For tests and sandboxes; `None`
    /// (the default) keeps the environment lookup. Ignored on Windows.
    pub config_home: Option<PathBuf>,
    /// macOS: report login launch as unsupported and create no LaunchAgent, for an app that handles
    /// login items itself. Ignored elsewhere. Default: off.
    pub macos_unsupported: bool,
    /// macOS: LaunchAgent plist (default) or `SMAppService.mainApp`. Ignored elsewhere.
    pub macos_backend: MacosBackend,
}

/// True when `options` make login launch unsupported on the platform (`target_macos`).
pub fn reports_unsupported(options: &AutostartOptions, target_macos: bool) -> bool {
    target_macos && options.macos_unsupported
}

impl Default for AutostartOptions {
    fn default() -> Self {
        Self {
            args: vec![BACKGROUND_ARG.to_owned()],
            low_priority_io: false,
            migrate_from_plugin_entry: false,
            startup_wm_class: None,
            config_home: None,
            macos_unsupported: false,
            macos_backend: MacosBackend::LaunchAgent,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartStatus {
    pub supported: bool,
    pub enabled: bool,
    /// Plist / desktop-entry path (None on Windows where the entry is a registry value).
    pub entry: Option<String>,
    /// macOS `SMAppService` state when that backend is in use (`None` for every other backend). When it
    /// is `requiresApproval`, `enabled` is false and the app should offer
    /// [`crate::login_item::open_login_items_settings`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_item: Option<LoginItemStatus>,
}

#[derive(Debug, Clone)]
pub struct AutostartSpec {
    /// Reverse-DNS or short id; the LaunchAgent label and the registry value name.
    pub app_id: String,
    pub app_name: String,
    pub executable: PathBuf,
    pub options: AutostartOptions,
    /// The name `tauri-plugin-autostart` keyed its entry by. Set (by the shell, from the package name)
    /// only when [`AutostartOptions::migrate_from_plugin_entry`] is on.
    pub legacy_plugin_name: Option<String>,
}

/// What [`migrate_plugin_entry`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutostartMigration {
    /// No `tauri-plugin-autostart` entry exists.
    NoLegacy,
    /// The legacy entry was replaced by the shell's entry and removed.
    Migrated,
}

/// The entries `tauri-plugin-autostart` writes for one entry name (see the module docs for where the
/// name comes from). Pure derivation, identical on every host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyAutostartNames {
    /// Windows: the value name under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, verbatim.
    /// The plugin also writes a same-named value under
    /// `HKCU\...\Explorer\StartupApproved\Run` (Task Manager's enabled flag), which the migration
    /// leaves in place: it is inert once the Run value is gone.
    pub windows_run_value: String,
    /// macOS (LaunchAgent launcher, the default): the plist `Label`, verbatim.
    pub macos_launch_agent_label: String,
    /// macOS: the plist path relative to the user's home, `Library/LaunchAgents/<name>.plist`.
    pub macos_plist_relative: PathBuf,
    /// Linux: the desktop entry relative to the user's home, `.config/autostart/<name>.desktop`
    /// (the plugin does not honour `XDG_CONFIG_HOME`).
    pub linux_desktop_relative: PathBuf,
}

impl LegacyAutostartNames {
    /// Derive the entries for the plugin's entry name.
    pub fn for_entry_name(name: &str) -> Self {
        Self {
            windows_run_value: name.to_owned(),
            macos_launch_agent_label: name.to_owned(),
            macos_plist_relative: PathBuf::from("Library/LaunchAgents")
                .join(format!("{name}.plist")),
            linux_desktop_relative: PathBuf::from(".config/autostart")
                .join(format!("{name}.desktop")),
        }
    }
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Program arguments for a macOS login item with the default `--background` argument.
pub fn macos_program_arguments(exe: &Path) -> Vec<String> {
    macos_program_arguments_with(exe, &[BACKGROUND_ARG.to_owned()])
}

/// Program arguments for a macOS login item. Inside a `.app` bundle the bundle is launched through
/// LaunchServices (`open -g -a <bundle> --args ...`) so it behaves like a Dock launch.
pub fn macos_program_arguments_with(exe: &Path, args: &[String]) -> Vec<String> {
    let s = exe.to_string_lossy();
    let mut out: Vec<String>;
    let in_bundle = s.find(".app/Contents/MacOS/");
    if let Some(idx) = in_bundle {
        let bundle = &s[..idx + 4];
        out = vec![
            "/usr/bin/open".into(),
            "-g".into(),
            "-a".into(),
            bundle.into(),
        ];
        if !args.is_empty() {
            out.push("--args".into());
        }
    } else {
        out = vec![s.into_owned()];
    }
    out.extend(args.iter().cloned());
    out
}

pub fn macos_plist(label: &str, args: &[String]) -> String {
    macos_plist_with(label, args, false)
}

/// A LaunchAgent plist. `low_priority_io` adds `LowPriorityIO`.
pub fn macos_plist_with(label: &str, args: &[String], low_priority_io: bool) -> String {
    let items: String = args
        .iter()
        .map(|a| format!("    <string>{}</string>\n", xml(a)))
        .collect();
    let low = if low_priority_io {
        "  <key>LowPriorityIO</key>\n  <true/>\n"
    } else {
        ""
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key>\n  <string>{}</string>\n  <key>ProgramArguments</key>\n  <array>\n{items}  </array>\n  <key>RunAtLoad</key>\n  <true/>\n  <key>ProcessType</key>\n  <string>Interactive</string>\n{low}</dict>\n</plist>\n",
        xml(label)
    )
}

fn desktop_exec_quote(v: &str) -> String {
    if !v
        .chars()
        .any(|c| matches!(c, ' ' | '\t' | '\n' | '"' | '$' | '`' | '\\'))
    {
        return v.to_owned();
    }
    let mut out = String::from("\"");
    for c in v.chars() {
        if matches!(c, '"' | '$' | '`' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

pub fn linux_desktop_entry(name: &str, exe: &Path) -> String {
    linux_desktop_entry_with(name, exe, &[BACKGROUND_ARG.to_owned()])
}

/// A desktop entry whose `Exec` line carries `args`.
pub fn linux_desktop_entry_with(name: &str, exe: &Path, args: &[String]) -> String {
    linux_desktop_entry_for(name, exe, args, None)
}

/// [`linux_desktop_entry_with`] plus `StartupWMClass=<wm_class>` when it is a usable single-line
/// value (blank values and values with control characters write no key).
pub fn linux_desktop_entry_for(
    name: &str,
    exe: &Path,
    args: &[String],
    wm_class: Option<&str>,
) -> String {
    // Control characters are refused on the raw value: trimming first would silently drop a
    // trailing CR or LF and write a key the caller did not validate.
    let class = wm_class
        .filter(|c| !c.chars().any(char::is_control))
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(|c| format!("StartupWMClass={c}\n"))
        .unwrap_or_default();
    let mut exec = desktop_exec_quote(&exe.to_string_lossy());
    for arg in args {
        exec.push(' ');
        exec.push_str(&desktop_exec_quote(arg));
    }
    format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\nTerminal=false\n{class}X-GNOME-Autostart-enabled=true\n")
}

/// The Windows Run command: the quoted executable, then each argument (quoted when it has spaces).
pub fn windows_run_command(exe: &Path, args: &[String]) -> String {
    let mut command = format!("\"{}\"", exe.display());
    for arg in args {
        command.push(' ');
        if arg.contains(' ') || arg.contains('"') {
            command.push('"');
            command.push_str(&arg.replace('"', "\\\""));
            command.push('"');
        } else {
            command.push_str(arg);
        }
    }
    command
}

/// `RIGHTKIT_SHELL_HOME`, honoured only by a test build or with the `host-env` feature (a QA or
/// sandbox entry). A shipped app ignores it: whoever sets its environment must not move its login
/// entry.
fn shell_home() -> Option<std::ffi::OsString> {
    if !cfg!(any(test, feature = "host-env")) {
        return None;
    }
    std::env::var_os("RIGHTKIT_SHELL_HOME").filter(|v| !v.is_empty())
}

/// Home directory for login entries. `host-env` redirects them (isolated QA runs and sandboxes
/// must never write the real user's LaunchAgents / autostart / config).
// Used by the macOS (LaunchAgents) and other-Unix (XDG autostart) paths; Windows uses the registry.
#[cfg_attr(windows, allow(dead_code))]
fn home() -> Option<PathBuf> {
    shell_home()
        .or_else(|| std::env::var_os("HOME"))
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// The login-item file for `stem` on this platform (None on Windows, where entries are registry
/// values).
#[cfg(not(windows))]
fn login_item_path(stem: &str, config_home: Option<&Path>) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        config_home
            .map(Path::to_path_buf)
            .or_else(home)
            .map(|h| h.join("Library/LaunchAgents").join(format!("{stem}.plist")))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(cfg) = config_home {
            return Some(cfg.join("autostart").join(format!("{stem}.desktop")));
        }
        let cfg = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| home().map(|h| h.join(".config")))?;
        Some(cfg.join("autostart").join(format!("{stem}.desktop")))
    }
}

/// Where `tauri-plugin-autostart` put its login item for `stem` (None on Windows).
#[cfg(not(windows))]
fn legacy_login_item_path(stem: &str, config_home: Option<&Path>) -> Option<PathBuf> {
    let names = LegacyAutostartNames::for_entry_name(stem);
    #[cfg(target_os = "macos")]
    {
        config_home
            .map(Path::to_path_buf)
            .or_else(home)
            .map(|h| h.join(names.macos_plist_relative))
    }
    #[cfg(not(target_os = "macos"))]
    {
        match config_home {
            // The injected directory is the config directory itself: `autostart/<name>.desktop`.
            Some(cfg) => Some(cfg.join("autostart").join(format!("{stem}.desktop"))),
            None => home().map(|h| h.join(names.linux_desktop_relative)),
        }
    }
}

/// The stem of the shell's own entry: `<app_id>.autostart` on macOS (the LaunchAgent label), the
/// app id elsewhere.
// Not used by the Windows backend.
#[cfg_attr(not(unix), allow(dead_code))]
fn our_stem(spec: &AutostartSpec) -> String {
    #[cfg(target_os = "macos")]
    {
        format!("{}.autostart", spec.app_id)
    }
    #[cfg(not(target_os = "macos"))]
    {
        spec.app_id.clone()
    }
}

/// Where the shell's login entry lives on this platform (None on Windows).
pub fn entry_path(spec: &AutostartSpec) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let _ = spec;
        None
    }
    #[cfg(not(windows))]
    {
        login_item_path(&our_stem(spec), spec.options.config_home.as_deref())
    }
}

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const STARTUP_APPROVED_KEY: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// The two registry keys Windows login items live under. Only [`migrate_plugin_entry_in`] takes
/// them, so tests can run the migration against a scratch key; everything else uses the real keys.
/// Ignored off Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryKeys {
    /// The `Run` key holding the command (`HKCU\...\CurrentVersion\Run`).
    pub run: String,
    /// The `StartupApproved\Run` key holding Task Manager's enabled or disabled flag per value name
    /// (a 12-byte `REG_BINARY`; `tauri-plugin-autostart` writes it as well as the Run value).
    pub startup_approved: String,
}

#[allow(clippy::derivable_impls)] // the Windows default is the real keys
impl Default for RegistryKeys {
    fn default() -> Self {
        #[cfg(windows)]
        {
            Self {
                run: RUN_KEY.to_owned(),
                startup_approved: STARTUP_APPROVED_KEY.to_owned(),
            }
        }
        #[cfg(not(windows))]
        {
            Self {
                run: String::new(),
                startup_approved: String::new(),
            }
        }
    }
}

/// True when a `StartupApproved` value says the user disabled the item in Task Manager. The rule is
/// `auto-launch` 0.5.0's own (`windows.rs`, `last_eight_bytes_all_zeros`): enabled when the last
/// eight bytes are all zero (`02 00 00 00 ...`), disabled when they hold the disable timestamp
/// (`03 00 00 00` plus a FILETIME). A value shorter than eight bytes is not a Task Manager record
/// and counts as enabled.
pub fn startup_approved_is_disabled(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && bytes.iter().rev().take(8).any(|b| *b != 0)
}

#[cfg(windows)]
fn reg(args: &[&str]) -> Result<std::process::Output, String> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg.exe")
        .creation_flags(0x0800_0000)
        .args(args)
        .output()
        .map_err(|e| format!("run reg.exe: {e}"))
}

/// The bytes of a `REG_BINARY` value, or None when the key or value is absent or not binary.
#[cfg(windows)]
fn reg_read_binary(key: &str, name: &str) -> Option<Vec<u8>> {
    let out = reg(&["QUERY", key, "/v", name]).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("REG_BINARY"))?;
    let hex = line.split("REG_BINARY").nth(1)?.trim();
    if hex.len() % 2 != 0 {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(windows)]
fn reg_write_binary(key: &str, name: &str, bytes: &[u8]) -> Result<(), String> {
    let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
    let out = reg(&["ADD", key, "/v", name, "/t", "REG_BINARY", "/d", &hex, "/f"])?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Whether `name` has a `Run` value that Windows will start: Task Manager's flag turns it off.
#[cfg(windows)]
fn run_entry_starts(keys: &RegistryKeys, name: &str) -> bool {
    reg(&["QUERY", &keys.run, "/v", name]).is_ok_and(|o| o.status.success())
        && !disabled_in_task_manager(keys, name)
}

#[cfg(windows)]
fn disabled_in_task_manager(keys: &RegistryKeys, name: &str) -> bool {
    reg_read_binary(&keys.startup_approved, name)
        .is_some_and(|bytes| startup_approved_is_disabled(&bytes))
}

/// The user turned login launch on: a flag left by Task Manager would keep the entry from starting.
#[cfg(windows)]
fn enable_in_task_manager(keys: &RegistryKeys, name: &str) -> Result<(), String> {
    if !disabled_in_task_manager(keys, name) {
        return Ok(());
    }
    let out = reg(&["DELETE", &keys.startup_approved, "/v", name, "/f"])?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// True when this call goes through `SMAppService` (see [`MacosBackend::ServiceManagement`]).
pub fn uses_service_management(spec: &AutostartSpec) -> bool {
    cfg!(target_os = "macos")
        && login_item::service_management_selected(
            spec.options.macos_backend == MacosBackend::ServiceManagement,
            login_item::available(),
            login_item::executable_in_app_bundle(&spec.executable),
            spec.options.config_home.is_some() || shell_home().is_some(),
        )
}

/// Enable or disable through `SMAppService`, then remove the shell's old LaunchAgent plist so the user
/// never has two login items.
fn set_enabled_service_management(
    spec: &AutostartSpec,
    enabled: bool,
) -> Result<AutostartStatus, String> {
    if enabled {
        login_item::register()?;
    } else {
        login_item::unregister()?;
    }
    remove_entry(spec)?;
    Ok(status(spec))
}

/// Move the shell's own LaunchAgent login item to `SMAppService`: when the backend is
/// [`MacosBackend::ServiceManagement`], usable here, and the shell's plist exists, register the app and
/// remove the plist. A `requiresApproval` result still counts as migrated (the item is registered,
/// pending the user's approval; read it with [`status`]). The plist file is removed; a job launchd
/// already loaded stops at the next login. Call it once at startup; the shell does when the backend
/// is on.
pub fn migrate_launch_agent(spec: &AutostartSpec) -> Result<AutostartMigration, String> {
    if reports_unsupported(&spec.options, cfg!(target_os = "macos"))
        || !uses_service_management(spec)
    {
        return Ok(AutostartMigration::NoLegacy);
    }
    let Some(path) = entry_path(spec) else {
        return Ok(AutostartMigration::NoLegacy);
    };
    if !path.exists() {
        return Ok(AutostartMigration::NoLegacy);
    }
    login_item::register()?;
    remove_entry(spec)?;
    Ok(AutostartMigration::Migrated)
}

pub fn status(spec: &AutostartSpec) -> AutostartStatus {
    if reports_unsupported(&spec.options, cfg!(target_os = "macos")) {
        return AutostartStatus {
            supported: false,
            enabled: false,
            entry: None,
            login_item: None,
        };
    }
    if uses_service_management(spec) {
        return match login_item::status() {
            Ok(item) => AutostartStatus {
                supported: true,
                enabled: item.is_enabled(),
                entry: None,
                login_item: Some(item),
            },
            Err(_) => AutostartStatus {
                supported: false,
                enabled: false,
                entry: None,
                login_item: None,
            },
        };
    }
    #[cfg(windows)]
    {
        let enabled = run_entry_starts(&RegistryKeys::default(), &spec.app_id);
        AutostartStatus {
            supported: true,
            enabled,
            entry: None,
            login_item: None,
        }
    }
    #[cfg(not(windows))]
    {
        match entry_path(spec) {
            Some(p) => AutostartStatus {
                supported: true,
                enabled: p.is_file(),
                entry: Some(p.to_string_lossy().into_owned()),
                login_item: None,
            },
            None => AutostartStatus {
                supported: false,
                enabled: false,
                entry: None,
                login_item: None,
            },
        }
    }
}

/// Enable or disable login launch. With [`AutostartOptions::migrate_from_plugin_entry`] and a
/// legacy name on the spec, the legacy entry is removed as well.
pub fn set_enabled(spec: &AutostartSpec, enabled: bool) -> Result<AutostartStatus, String> {
    if reports_unsupported(&spec.options, cfg!(target_os = "macos")) {
        // Nothing was ever written, so turning it off has nothing to undo.
        return if enabled {
            Err("login launch is not supported by this app on macOS".into())
        } else {
            Ok(status(spec))
        };
    }
    if uses_service_management(spec) {
        set_enabled_service_management(spec, enabled)?;
    } else if enabled {
        let keys = RegistryKeys::default();
        write_entry(&keys, spec)?;
        #[cfg(windows)]
        enable_in_task_manager(&keys, &spec.app_id)?;
    } else {
        remove_entry(spec)?;
    }
    if spec.options.migrate_from_plugin_entry {
        if let Some(legacy) = spec.legacy_plugin_name.as_deref() {
            remove_legacy(&RegistryKeys::default(), spec, legacy)?;
        }
    }
    Ok(status(spec))
}

/// One-time migration from `tauri-plugin-autostart`: when the legacy entry `legacy_name` exists,
/// write the shell's entry with the configured options and remove the legacy one. The user's
/// login-at-start choice is kept: a legacy entry means login launch was on.
pub fn migrate_plugin_entry(
    spec: &AutostartSpec,
    legacy_name: &str,
) -> Result<AutostartMigration, String> {
    migrate_plugin_entry_in(&RegistryKeys::default(), spec, legacy_name)
}

/// [`migrate_plugin_entry`] against explicit registry keys.
///
/// On Windows the plugin wrote two values under `legacy_name`: the command under `Run`, and Task
/// Manager's flag under `StartupApproved\Run`. Migration carries both. A legacy flag that says
/// the user disabled the item is copied to the shell's value name, so a user who turned login launch
/// off in Task Manager stays off; an enabled or absent flag changes nothing. The legacy flag value
/// is then removed along with the legacy command (unless the shell's entry uses the same name, in
/// which case the flag already applies to it).
pub fn migrate_plugin_entry_in(
    keys: &RegistryKeys,
    spec: &AutostartSpec,
    legacy_name: &str,
) -> Result<AutostartMigration, String> {
    if reports_unsupported(&spec.options, cfg!(target_os = "macos")) {
        // This host declined macOS login items: write nothing, leave the legacy entry alone.
        return Ok(AutostartMigration::NoLegacy);
    }
    if !legacy_present(keys, legacy_name, spec.options.config_home.as_deref()) {
        return Ok(AutostartMigration::NoLegacy);
    }
    #[cfg(windows)]
    let carried = reg_read_binary(&keys.startup_approved, legacy_name)
        .filter(|bytes| startup_approved_is_disabled(bytes));
    if uses_service_management(spec) {
        login_item::register()?;
        remove_entry(spec)?;
    } else {
        write_entry(keys, spec)?;
    }
    #[cfg(windows)]
    if let Some(bytes) = carried {
        reg_write_binary(&keys.startup_approved, &spec.app_id, &bytes)?;
    }
    remove_legacy(keys, spec, legacy_name)?;
    Ok(AutostartMigration::Migrated)
}

/// Give the shell's own login entry the configured arguments when an older version wrote it without any, so a login
/// start stays in the background. An absent entry stays absent, and an entry that starts another program (a second
/// copy of the app, a test build) is left alone. True when it was rewritten.
pub fn add_missing_args(spec: &AutostartSpec) -> Result<bool, String> {
    let keys = RegistryKeys::default();
    if spec.options.args.is_empty()
        || reports_unsupported(&spec.options, cfg!(target_os = "macos"))
        || uses_service_management(spec)
        || !entry_without_args(&keys, spec)
    {
        return Ok(false);
    }
    write_entry(&keys, spec)?;
    Ok(true)
}

/// Whether the shell's entry starts this executable with no argument.
fn entry_without_args(keys: &RegistryKeys, spec: &AutostartSpec) -> bool {
    #[cfg(windows)]
    {
        reg(&["QUERY", &keys.run, "/v", &spec.app_id])
            .ok()
            .filter(|out| out.status.success())
            .is_some_and(|out| {
                run_value_without_args(&String::from_utf8_lossy(&out.stdout), &spec.executable)
            })
    }
    #[cfg(not(windows))]
    {
        let _ = keys;
        let mut bare = spec.clone();
        bare.options.args.clear();
        entry_path(spec)
            .and_then(|path| fs::read_to_string(path).ok())
            .is_some_and(|body| body == entry_body(&bare))
    }
}

/// Whether the `reg QUERY` answer `out` holds a command that is only `exe`, quoted or not (`tauri-plugin-autostart`
/// wrote it bare, with a space after it).
#[cfg(any(windows, test))]
fn run_value_without_args(out: &str, exe: &Path) -> bool {
    out.lines()
        .find_map(|line| line.split_once("REG_SZ"))
        .is_some_and(|(_, command)| {
            command
                .trim()
                .trim_matches('"')
                .eq_ignore_ascii_case(&exe.to_string_lossy())
        })
}

/// The login entry's file content.
#[cfg(not(windows))]
fn entry_body(spec: &AutostartSpec) -> String {
    #[cfg(target_os = "macos")]
    {
        macos_plist_with(
            &our_stem(spec),
            &macos_program_arguments_with(&spec.executable, &spec.options.args),
            spec.options.low_priority_io,
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        linux_desktop_entry_for(
            &spec.app_name,
            &spec.executable,
            &spec.options.args,
            spec.options.startup_wm_class.as_deref(),
        )
    }
}

fn write_entry(keys: &RegistryKeys, spec: &AutostartSpec) -> Result<(), String> {
    #[cfg(not(windows))]
    let _ = keys;
    #[cfg(windows)]
    {
        let command = windows_run_command(&spec.executable, &spec.options.args);
        let out = reg(&[
            "ADD",
            &keys.run,
            "/v",
            &spec.app_id,
            "/t",
            "REG_SZ",
            "/d",
            &command,
            "/f",
        ])?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let Some(path) = entry_path(spec) else {
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        }
        fs::write(&path, entry_body(spec)).map_err(|e| format!("write {}: {e}", path.display()))
    }
}

fn remove_entry(spec: &AutostartSpec) -> Result<(), String> {
    #[cfg(windows)]
    {
        // A missing value is already the desired state.
        let _ = reg(&["DELETE", RUN_KEY, "/v", &spec.app_id, "/f"]);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let Some(path) = entry_path(spec) else {
            return Ok(());
        };
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("remove {}: {e}", path.display())),
        }
    }
}

fn legacy_present(keys: &RegistryKeys, legacy_name: &str, config_home: Option<&Path>) -> bool {
    #[cfg(not(windows))]
    let _ = keys;
    #[cfg(windows)]
    let _ = config_home;
    #[cfg(windows)]
    {
        reg(&["QUERY", &keys.run, "/v", legacy_name])
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        legacy_login_item_path(legacy_name, config_home).is_some_and(|p| p.exists())
    }
}

/// Remove the legacy entry, unless it is the same entry as the shell's own (then it was overwritten).
fn remove_legacy(
    keys: &RegistryKeys,
    spec: &AutostartSpec,
    legacy_name: &str,
) -> Result<bool, String> {
    #[cfg(not(windows))]
    let _ = keys;
    #[cfg(windows)]
    {
        // The registry ignores case: a name that differs only in case is the entry just written.
        if legacy_name.eq_ignore_ascii_case(&spec.app_id)
            || !legacy_present(keys, legacy_name, spec.options.config_home.as_deref())
        {
            return Ok(false);
        }
        let out = reg(&["DELETE", &keys.run, "/v", legacy_name, "/f"])?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
        }
        // The flag is inert without the command; a missing flag is already the desired state.
        let _ = reg(&["DELETE", &keys.startup_approved, "/v", legacy_name, "/f"]);
        Ok(true)
    }
    #[cfg(not(windows))]
    {
        let Some(legacy) = legacy_login_item_path(legacy_name, spec.options.config_home.as_deref())
        else {
            return Ok(false);
        };
        if entry_path(spec).as_ref() == Some(&legacy) || !legacy.exists() {
            return Ok(false);
        }
        fs::remove_file(&legacy).map_err(|e| format!("remove {}: {e}", legacy.display()))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn spec(app_id: &str, options: AutostartOptions, legacy: Option<&str>) -> AutostartSpec {
        AutostartSpec {
            app_id: app_id.into(),
            app_name: "Demo".into(),
            executable: PathBuf::from("/Applications/Demo.app/Contents/MacOS/Demo"),
            options,
            legacy_plugin_name: legacy.map(str::to_owned),
        }
    }

    #[test]
    fn pure_builders_place_arguments_and_low_priority_io() {
        let args = vec!["--background".to_owned(), "--quiet".to_owned()];
        let bundled = macos_program_arguments_with(
            Path::new("/Applications/Demo.app/Contents/MacOS/Demo"),
            &args,
        );
        assert_eq!(
            &bundled[..4],
            ["/usr/bin/open", "-g", "-a", "/Applications/Demo.app"]
        );
        assert_eq!(&bundled[4..], ["--args", "--background", "--quiet"]);

        let plain = macos_program_arguments_with(Path::new("/usr/local/bin/demo"), &args);
        assert_eq!(
            plain,
            vec!["/usr/local/bin/demo", "--background", "--quiet"]
        );

        assert!(macos_plist_with("x", &args, true).contains("<key>LowPriorityIO</key>"));
        assert!(!macos_plist_with("x", &args, false).contains("LowPriorityIO"));

        assert_eq!(
            windows_run_command(
                Path::new(r"C:\Program Files\Demo\demo.exe"),
                &["--background".to_owned(), "a b".to_owned()],
            ),
            r#""C:\Program Files\Demo\demo.exe" --background "a b""#
        );
    }

    #[test]
    fn the_linux_entry_gains_startup_wm_class_only_when_asked() {
        let exe = Path::new("/opt/code/coderight");
        let args = [BACKGROUND_ARG.to_owned()];
        let plain = linux_desktop_entry_for("CodeRight", exe, &args, None);
        assert!(!plain.contains("StartupWMClass"));
        // Byte-identical to the entry written before the option existed.
        assert_eq!(plain, linux_desktop_entry_with("CodeRight", exe, &args));

        let with = linux_desktop_entry_for("CodeRight", exe, &args, Some("coderight"));
        assert!(with.contains("\nStartupWMClass=coderight\n"));
        assert!(with.starts_with("[Desktop Entry]\n"));
        assert!(with.contains("Exec=/opt/code/coderight --background\n"));
    }

    #[test]
    fn a_wm_class_cannot_inject_extra_desktop_keys() {
        let exe = Path::new("/opt/code/coderight");
        for bad in ["x\nExec=/bin/evil", "x\r", "", "  "] {
            let body = linux_desktop_entry_for("CodeRight", exe, &[], Some(bad));
            assert!(!body.contains("StartupWMClass"), "{bad:?}");
            assert!(!body.contains("evil"));
        }
    }

    #[test]
    fn macos_unsupported_is_a_host_choice_and_the_default_is_unchanged() {
        assert!(!reports_unsupported(&AutostartOptions::default(), true));
        let off = AutostartOptions {
            macos_unsupported: true,
            ..AutostartOptions::default()
        };
        assert!(reports_unsupported(&off, true));
        assert!(!reports_unsupported(&off, false), "only macOS is affected");
    }

    #[test]
    fn a_run_value_with_only_the_program_is_recognised() {
        let exe = Path::new(r"C:\Program Files\Demo\demo.exe");
        let answer = |command: &str| {
            format!("\r\nHKEY_CURRENT_USER\\...\\Run\r\n    demo    REG_SZ    {command}\r\n\r\n")
        };
        assert!(run_value_without_args(
            &answer(r#""C:\Program Files\Demo\demo.exe""#),
            exe
        ));
        assert!(run_value_without_args(
            &answer(r"C:\program files\Demo\demo.exe "),
            exe
        ));
        for command in [
            r#""C:\Program Files\Demo\demo.exe" --background"#,
            r#""C:\Program Files\Demo\demo-dev.exe""#,
            "",
        ] {
            assert!(!run_value_without_args(&answer(command), exe), "{command}");
        }
    }

    #[test]
    fn startup_approved_flag_rule_matches_auto_launch() {
        assert!(!startup_approved_is_disabled(&[
            2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ]));
        assert!(startup_approved_is_disabled(&[
            3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8
        ]));
        assert!(
            !startup_approved_is_disabled(&[3, 0, 0]),
            "too short to be a Task Manager record"
        );
        assert!(!startup_approved_is_disabled(&[]));
    }

    #[cfg(windows)]
    #[test]
    fn a_task_manager_disable_reads_as_off_until_the_user_turns_it_on() {
        let root = format!(
            r"HKCU\Software\RightKitTest\autostart-{}",
            std::process::id()
        );
        let keys = RegistryKeys {
            run: format!(r"{root}\Run"),
            startup_approved: format!(r"{root}\StartupApproved"),
        };
        write_entry(&keys, &spec("demo", AutostartOptions::default(), None)).unwrap();
        assert!(run_entry_starts(&keys, "demo"));

        reg_write_binary(
            &keys.startup_approved,
            "demo",
            &[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8],
        )
        .unwrap();
        assert!(!run_entry_starts(&keys, "demo"));

        enable_in_task_manager(&keys, "demo").unwrap();
        assert!(run_entry_starts(&keys, "demo"));
        let _ = reg(&["DELETE", &root, "/f"]);
    }

    // The entries below are written under a temporary home, never the real user's.
    #[cfg(not(windows))]
    mod posix_entries {
        use super::*;

        /// The path of the shell's entry for `app_id`, derived the way the platform does.
        fn our_entry(home: &Path, app_id: &str) -> PathBuf {
            if cfg!(target_os = "macos") {
                home.join("Library/LaunchAgents")
                    .join(format!("{app_id}.autostart.plist"))
            } else {
                home.join(".config/autostart")
                    .join(format!("{app_id}.desktop"))
            }
        }

        /// The path of an entry written by `tauri-plugin-autostart` under the package name.
        fn legacy_entry(home: &Path, name: &str) -> PathBuf {
            if cfg!(target_os = "macos") {
                home.join("Library/LaunchAgents")
                    .join(format!("{name}.plist"))
            } else {
                home.join(".config/autostart")
                    .join(format!("{name}.desktop"))
            }
        }

        #[test]
        fn the_entry_carries_the_options_and_migration_leaves_one_login_item() {
            let home = tempfile::tempdir().unwrap();
            std::env::set_var("RIGHTKIT_SHELL_HOME", home.path());
            std::env::set_var("XDG_CONFIG_HOME", home.path().join(".config"));

            // An earlier build's login item, written by tauri-plugin-autostart under the package name.
            let legacy = legacy_entry(home.path(), "demo");
            std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
            std::fs::write(&legacy, "legacy plugin entry").unwrap();

            let options = AutostartOptions {
                args: vec!["--background".into(), "--quiet".into()],
                low_priority_io: true,
                migrate_from_plugin_entry: true,
                ..AutostartOptions::default()
            };
            let demo = spec("com.example.demo", options, Some("demo"));

            // Migration: the shell's entry is written with the options, and the legacy entry is removed.
            assert_eq!(
                migrate_plugin_entry(&demo, "demo").unwrap(),
                AutostartMigration::Migrated
            );
            assert!(!legacy.exists(), "the legacy login item must be removed");
            assert_eq!(
                migrate_plugin_entry(&demo, "demo").unwrap(),
                AutostartMigration::NoLegacy
            );

            let ours = our_entry(home.path(), "com.example.demo");
            let body = std::fs::read_to_string(&ours).unwrap();
            assert!(
                body.contains("--quiet"),
                "the configured arguments are written"
            );
            if cfg!(target_os = "macos") {
                assert!(body.contains("<key>LowPriorityIO</key>"));
                assert!(body.contains("/usr/bin/open"));
            }
            assert!(status(&demo).enabled);

            // Disabling removes the shell's entry, and with the migration flag it also leaves no legacy entry.
            let after_off = set_enabled(&demo, false).unwrap();
            assert!(!after_off.enabled);
            assert!(!ours.exists());

            // Default options write the plain background entry, with no LowPriorityIO.
            let plain = spec("com.example.plain", AutostartOptions::default(), None);
            set_enabled(&plain, true).unwrap();
            let body =
                std::fs::read_to_string(our_entry(home.path(), "com.example.plain")).unwrap();
            assert!(body.contains("--background"));
            assert!(!body.contains("LowPriorityIO"));
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn an_unsupported_macos_host_creates_no_launch_agent() {
            let home = tempfile::tempdir().unwrap();
            let options = AutostartOptions {
                macos_unsupported: true,
                config_home: Some(home.path().to_path_buf()),
                ..AutostartOptions::default()
            };
            let s = spec("com.example.nolaunch", options, None);
            let st = status(&s);
            assert!(!st.supported && !st.enabled && st.entry.is_none());
            assert!(set_enabled(&s, true).is_err());
            assert!(
                !home.path().join("Library").exists(),
                "nothing may be written"
            );
            // Turning it off is harmless.
            assert!(set_enabled(&s, false).is_ok());
        }

        #[test]
        fn an_own_entry_without_arguments_gets_them_and_no_other_entry_is_touched() {
            let home = tempfile::tempdir().unwrap();
            let options = |args: &[&str]| AutostartOptions {
                args: args.iter().map(|a| (*a).to_owned()).collect(),
                config_home: Some(home.path().to_path_buf()),
                ..AutostartOptions::default()
            };
            let now = spec("com.example.old", options(&[BACKGROUND_ARG]), None);
            let path = entry_path(&now).unwrap();
            assert!(!add_missing_args(&now).unwrap());
            assert!(!path.exists(), "an absent entry stays absent");

            set_enabled(&spec("com.example.old", options(&[]), None), true).unwrap();
            let mut other = now.clone();
            other.executable = PathBuf::from("/opt/other/demo-dev");
            assert!(!add_missing_args(&other).unwrap());
            assert!(!fs::read_to_string(&path).unwrap().contains(BACKGROUND_ARG));

            assert!(add_missing_args(&now).unwrap());
            assert!(fs::read_to_string(&path).unwrap().contains(BACKGROUND_ARG));
            assert!(!add_missing_args(&now).unwrap(), "nothing is left to do");
        }

        #[test]
        fn an_injected_config_home_places_the_entry_without_touching_the_environment() {
            let home = tempfile::tempdir().unwrap();
            let options = AutostartOptions {
                config_home: Some(home.path().to_path_buf()),
                startup_wm_class: Some("demo-class".into()),
                ..AutostartOptions::default()
            };
            let s = spec("com.example.injected", options, None);
            let expected = if cfg!(target_os = "macos") {
                home.path()
                    .join("Library/LaunchAgents/com.example.injected.autostart.plist")
            } else {
                home.path().join("autostart/com.example.injected.desktop")
            };
            assert_eq!(entry_path(&s), Some(expected.clone()));
            set_enabled(&s, true).unwrap();
            assert!(expected.is_file());
            if !cfg!(target_os = "macos") {
                let body = std::fs::read_to_string(&expected).unwrap();
                assert!(body.contains("StartupWMClass=demo-class"));
            }
            assert!(status(&s).enabled);
            set_enabled(&s, false).unwrap();
            assert!(!expected.exists());
        }

        #[test]
        fn service_management_is_opt_in_and_a_redirected_home_never_selects_it() {
            assert_eq!(
                AutostartOptions::default().macos_backend,
                MacosBackend::LaunchAgent
            );
            // A sandboxed run (config_home) must not register the real user's login item: it keeps the plist.
            let home = tempfile::tempdir().unwrap();
            let options = AutostartOptions {
                macos_backend: MacosBackend::ServiceManagement,
                config_home: Some(home.path().to_path_buf()),
                ..AutostartOptions::default()
            };
            let s = spec("com.example.sm", options, None);
            assert!(!uses_service_management(&s));
            let st = set_enabled(&s, true).unwrap();
            assert!(st.supported);
            assert!(st.login_item.is_none());
        }
    }
}
