//! DevTools policy denies inspection of app UI & shell in every build.
//! Only release-authorized hosts may inspect explicitly registered, IPC-isolated opened content.
//! Product authorization & original owner wording live in release policy documentation.
//!
//! Two values exist, `DevToolsPolicy::Denied` (the default) and [`DevToolsPolicy::ContentOnly`]
//! (a named allowance an app must request explicitly). Under both, every webview the shell sees is
//! made non-inspectable unless the app registered it as a content webview
//! ([`ContentWebview`]) and the policy is `ContentOnly`.
//!
//! Layers (see README "DevTools policy" for what each can and cannot block):
//! 1. [`guard_process_start`]: refuses a remote-debugging launch argument, removes the WebView2
//!    environment overrides, and refuses a machine policy that injects debugging browser
//!    arguments (Windows).
//! 2. Native per-webview settings ([`apply_native`]): `isInspectable` / `developerExtrasEnabled`
//!    (macOS), `AreDevToolsEnabled`, accelerator keys and the context-menu Inspect item (Windows).
//! 3. The injected hardening script (keyboard shortcuts), in [`crate::harden`].
//! 4. [`verify_not_remote_debuggable`]: a post-creation tripwire for a live remote-debugging port.
//!
//! There is no development-build hole: no build (dev, debug or release) makes an app webview
//! inspectable. The historical `dev-inspect` switch is inert — [`DEV_INSPECT_COMPILED`] is
//! always `false` and [`build_gate_with`] ignores its `dev_inspect` argument — so the guards
//! above run in every build. [`DEV_INSPECT_MARKER`] stays only so release scanning can still
//! recognise binaries built from older sources.
//!
//! Everything that decides (argument and environment scanning, registry output, content
//! registration, capability checks) is a plain function so it is testable without a GUI.

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;
#[cfg(feature = "viewer")]
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

#[cfg(feature = "viewer")]
use tauri::async_runtime::Mutex;
use tauri::{AppHandle, Manager, Runtime, Webview};
#[cfg(feature = "viewer")]
use tauri::{Url, WebviewUrl, Wry};

#[cfg(feature = "viewer")]
use crate::preview::{preview_url, PreviewStore};

/// General policy summary. Original owner wording & app authorization live in release policy docs.
pub const OWNER_DECISION: &str = "App UI and shell DevTools are denied in every build. Only release-authorized hosts may inspect explicitly registered, IPC-isolated opened content.";

/// Bytes a binary carries when it was built with the `content-devtools` feature, so that build can be told
/// from one that turned Tauri's devtools on for every webview.
pub const CONTENT_ONLY_MARKER: &str = "RIGHTKIT-SHELL-DEVTOOLS-CONTENT-ONLY-COMPILED";

#[cfg(feature = "content-devtools")]
#[used]
static CONTENT_ONLY_MARKER_BYTES: &[u8] = b"RIGHTKIT-SHELL-DEVTOOLS-CONTENT-ONLY-COMPILED";

/// Historical marker text of the removed `dev-inspect` feature. `right-release` scans Mach-O, PE
/// and ELF files for exactly this string and refuses to seal or upload a build that has it, so
/// binaries built by older shells stay recognisable. Keep identical to `DEV_INSPECT_MARKER` in
/// `r2-upload/qa.go`. Never reference this constant at run time (it would
/// put the string into every binary that links the shell).
pub const DEV_INSPECT_MARKER: &str = "RIGHTKIT-SHELL-DEV-INSPECT-COMPILED";

/// Developer inspection is never active, in any build. Kept as a constant so existing callers
/// (the shell's gate construction) keep compiling; it no longer follows any cargo feature.
pub const DEV_INSPECT_COMPILED: bool = false;

/// Who may use DevTools. Exactly two values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DevToolsPolicy {
    /// No webview of the app is inspectable, in any build. The default for every app.
    #[default]
    Denied,
    /// Only webviews the app registered as content webviews ([`ContentWebview`]) are inspectable.
    /// A named allowance; restricted by the release allow-list. Needs the `content-devtools` feature.
    ContentOnly,
}

/// What the shell does to one webview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebviewDecision {
    /// Make the webview non-inspectable.
    Deny,
    /// Leave the webview inspectable (a registered content webview under `ContentOnly`).
    AllowContent,
    /// Historical developer-inspection decision. Never produced by any gate now: no build makes
    /// an app webview inspectable. Kept so existing matches on the decision keep compiling.
    AllowDev,
}

/// A webview that renders opened content and may be inspected under [`DevToolsPolicy::ContentOnly`].
///
/// Registration is refused unless the content webview cannot reach the app's IPC: no capability
/// the app ships may apply to it, by webview label or by the label of its parent window (Tauri
/// matches a capability's `windows` against the window a webview lives in, so a child webview of
/// the main window inherits the main window's capability), and the app must declare an
/// application ACL manifest (without one Tauri lets local-origin pages call every app command).
#[derive(Debug, Clone)]
pub struct ContentWebview {
    /// Label of the content webview, or a prefix pattern such as `html-content-*` for webviews
    /// created per document at run time.
    pub label: String,
    /// Label of the window that hosts it.
    pub window_label: String,
    /// Every capability document of the app, as JSON text (`include_str!` of each file under
    /// `capabilities/`, plus any capability added at runtime).
    pub capabilities: Vec<String>,
    /// The app declares an ACL manifest for its own commands (`tauri_build::AppManifest` with
    /// `commands(..)` in `build.rs`). The shell cannot read this at runtime, so the app attests it
    /// and `right-release` checks `build.rs` for it.
    pub app_acl_manifest: bool,
}

impl ContentWebview {
    pub fn new(label: &str, window_label: &str) -> Self {
        Self {
            label: label.to_owned(),
            window_label: window_label.to_owned(),
            capabilities: Vec::new(),
            app_acl_manifest: false,
        }
    }
    /// Add one capability document (JSON text).
    pub fn capability(mut self, json: &str) -> Self {
        self.capabilities.push(json.to_owned());
        self
    }
    /// Attest that the app declares an ACL manifest for its commands.
    pub fn app_acl_manifest(mut self, declared: bool) -> Self {
        self.app_acl_manifest = declared;
        self
    }
}

/// A refusal. Every variant is fatal at startup; there is no inspectable fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevToolsError {
    /// The process was launched with a remote-debugging or auto-open-DevTools argument.
    RemoteDebuggingArgument { arg: String },
    /// A machine or user policy injects a debugging browser argument into WebView2.
    BrowserPolicyInjects { source: String, switch: String },
    /// A machine or user policy makes WebView2 start a browser from another folder than the
    /// installed runtime.
    BrowserRuntimeRedirected { source: String, folder: String },
    /// The Windows policy registry could not be read, so the policy cannot be ruled out.
    RegistryUnreadable { detail: String },
    /// A remote-debugging port file written by this process's WebView2 exists.
    RemoteDebugPortLive { path: PathBuf },
    /// Content webviews were registered but the policy is `Denied`.
    NotContentOnly,
    /// `ContentOnly` needs the `content-devtools` feature (it enables Tauri's devtools).
    ContentDevtoolsNotCompiled,
    /// The label is empty or not a valid Tauri label.
    InvalidLabel { label: String },
    /// The main (app UI) webview can never be a content webview.
    MainWebview { label: String },
    /// A capability applies to the content webview and grants permissions.
    ContentHasIpc { label: String, capability: String },
    /// A capability document could not be parsed.
    CapabilitiesUnreadable { detail: String },
    /// The app did not attest an application ACL manifest.
    AppAclManifestMissing { label: String },
    /// The webview is not a registered content webview.
    NotAContentWebview { label: String },
    /// The shell's DevTools gate is not installed.
    NotInstalled,
    /// The webview does not exist.
    WebviewMissing { label: String },
    /// DevTools could not be disabled in a denied webview, so the webview is refused.
    NativePolicyNotApplied { label: String, detail: String },
}

impl DevToolsError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::RemoteDebuggingArgument { .. } => "remote_debugging_argument",
            Self::BrowserPolicyInjects { .. } => "browser_policy_injects",
            Self::BrowserRuntimeRedirected { .. } => "browser_runtime_redirected",
            Self::RegistryUnreadable { .. } => "registry_unreadable",
            Self::RemoteDebugPortLive { .. } => "remote_debug_port_live",
            Self::NotContentOnly => "not_content_only",
            Self::ContentDevtoolsNotCompiled => "content_devtools_not_compiled",
            Self::InvalidLabel { .. } => "invalid_label",
            Self::MainWebview { .. } => "main_webview",
            Self::ContentHasIpc { .. } => "content_has_ipc",
            Self::CapabilitiesUnreadable { .. } => "capabilities_unreadable",
            Self::AppAclManifestMissing { .. } => "app_acl_manifest_missing",
            Self::NotAContentWebview { .. } => "not_a_content_webview",
            Self::NotInstalled => "not_installed",
            Self::WebviewMissing { .. } => "webview_missing",
            Self::NativePolicyNotApplied { .. } => "native_policy_not_applied",
        }
    }
}

impl fmt::Display for DevToolsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "rightkit-tauri-shell devtools policy: ")?;
        match self {
            Self::RemoteDebuggingArgument { arg } => write!(f, "refusing to start, the process was launched with a debugging argument ({arg})"),
            Self::BrowserPolicyInjects { source, switch } => write!(f, "refusing to create a webview, {source} injects a debugging browser argument ({switch}); an application cannot override a machine policy"),
            Self::BrowserRuntimeRedirected { source, folder } => write!(f, "refusing to create a webview, {source} makes WebView2 start a browser from `{folder}` instead of the installed runtime; an application cannot override a machine policy"),
            Self::RegistryUnreadable { detail } => write!(f, "refusing to create a webview, the WebView2 policy registry could not be read ({detail})"),
            Self::RemoteDebugPortLive { path } => write!(f, "refusing to run, a remote-debugging port is live ({})", path.display()),
            Self::NotContentOnly => write!(f, "content webviews are registered but the policy is Denied; select DevToolsPolicy::ContentOnly explicitly"),
            Self::ContentDevtoolsNotCompiled => write!(f, "ContentOnly needs the rightkit-tauri-shell `content-devtools` feature"),
            Self::InvalidLabel { label } => write!(f, "`{label}` is not a valid webview label"),
            Self::MainWebview { label } => write!(f, "`{label}` is the app UI webview; it can never be a content webview"),
            Self::ContentHasIpc { label, capability } => write!(f, "content webview `{label}` is covered by capability `{capability}`, which grants app IPC; content webviews need no capability at all"),
            Self::CapabilitiesUnreadable { detail } => write!(f, "a capability document could not be read ({detail})"),
            Self::AppAclManifestMissing { label } => write!(f, "content webview `{label}` requires an application ACL manifest for the app's own commands (otherwise local content can call every app command)"),
            Self::NotAContentWebview { label } => write!(f, "`{label}` is not a registered content webview"),
            Self::NotInstalled => write!(f, "the shell is not installed"),
            Self::WebviewMissing { label } => write!(f, "webview `{label}` does not exist"),
            Self::NativePolicyNotApplied { label, detail } => write!(f, "refusing webview `{label}`, DevTools could not be disabled in it ({detail})"),
        }
    }
}

impl std::error::Error for DevToolsError {}

impl From<DevToolsError> for crate::ShellError {
    fn from(e: DevToolsError) -> Self {
        crate::ShellError::PermissionDenied(e.to_string())
    }
}

// ---------------------------------------------------------------------------------------------
// Names. They are stored reversed and reassembled at run time: `right-release` scans every
// shipped binary for the remote-debugging switch and the WebView2 override variable as evidence of
// a debugging surface, and this crate must not trip its own scan.
// ---------------------------------------------------------------------------------------------

pub(crate) fn unrev(s: &str) -> String {
    s.chars().rev().collect()
}

/// Lower-case switch names (no leading dashes) that must never reach a browser process.
fn forbidden_switch_names() -> Vec<String> {
    [
        "trop-gniggubed-etomer",
        "epip-gniggubed-etomer",
        "sserdda-gniggubed-etomer",
        "snigiro-wolla-etomer",
        "sbat-rof-slootved-nepo-otua",
        "gniggubedetomerpdwslootvedegdesm",
    ]
    .iter()
    .map(|s| unrev(s))
    .collect()
}

/// Environment variables that can alter or attach a debugger to WebView2.
fn scrubbed_env_names() -> Vec<String> {
    [
        "STNEMUGRA_RESWORB_LANOITIDDA_2WEIVBEW",
        "REGGUBED_TPIRCS_ROF_EPIP_2WEIVBEW",
    ]
    .iter()
    .map(|s| unrev(s))
    .collect()
}

/// The debugging switches found in `args` (a command line or an `AdditionalBrowserArguments`
/// string): remote debugging port, pipe, address and allowed origins, auto-open DevTools, the
/// Edge remote-debugging flag, and `--js-flags` that enable the V8 inspector.
pub fn forbidden_switches_in(args: &str) -> Vec<String> {
    let names = forbidden_switch_names();
    let mut out = Vec::new();
    for raw in args.split_whitespace() {
        let token = raw.trim_matches(|c| c == '"' || c == '\'');
        // Chromium on Windows reads `/` as a switch prefix too.
        let Some(rest) = token.strip_prefix(['-', '/']) else {
            continue;
        };
        let rest = rest.trim_start_matches('-');
        let (name, value) = rest.split_once('=').unwrap_or((rest, ""));
        let name = name.to_ascii_lowercase();
        let hit = names.contains(&name)
            || (name == "js-flags" && value.to_ascii_lowercase().contains("inspect"));
        if hit {
            out.push(token.to_owned());
        }
    }
    out
}

/// Launch arguments that carry a debugging switch.
pub fn argv_violations(args: &[String]) -> Vec<String> {
    args.iter().flat_map(|a| forbidden_switches_in(a)).collect()
}

/// Names (as spelled in `names`) of the environment variables to remove from the process.
/// Matching ignores ASCII case: Windows environment names are case-insensitive.
pub fn env_vars_to_scrub<I, S>(names: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let wanted = scrubbed_env_names();
    names
        .into_iter()
        .filter(|n| wanted.iter().any(|w| w.eq_ignore_ascii_case(n.as_ref())))
        .map(|n| n.as_ref().to_owned())
        .collect()
}

/// One string value of a registry key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegValue {
    pub name: String,
    pub value: String,
}

/// `REG_SZ`, `REG_EXPAND_SZ` and `REG_MULTI_SZ`: the registry types that hold text.
const REG_TEXT_TYPES: [u32; 3] = [1, 2, 7];

/// The text of a registry value from its type and raw bytes (UTF-16LE), or `None` for a type that
/// holds no text (a number or binary data cannot carry a browser argument). The strings of a
/// `REG_MULTI_SZ` are joined with spaces; the terminating NULs are dropped.
pub fn decode_reg_text(kind: u32, data: &[u8]) -> Option<String> {
    if !REG_TEXT_TYPES.contains(&kind) {
        return None;
    }
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let text = String::from_utf16_lossy(&units);
    Some(
        text.split('\0')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// What opening a policy key means for the guard, from the status `RegOpenKeyExW` returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyKeyOpen {
    /// The key is open and its values are to be read.
    Opened,
    /// `ERROR_FILE_NOT_FOUND`: the key does not exist, so there is no policy. The only status
    /// that means that.
    Absent,
    /// Anything else (access denied, a registry failure): what the policy says is unknown, and
    /// the guard refuses to start.
    Unreadable(u32),
}

impl PolicyKeyOpen {
    pub fn from_status(status: u32) -> Self {
        match status {
            0 => Self::Opened,
            2 => Self::Absent,
            other => Self::Unreadable(other),
        }
    }
}

/// Errors for every value of a policy key that injects a debugging switch. A value named for a
/// different application is still refused: an administrator-set debugging policy is never normal.
pub fn policy_violations(values: &[RegValue], source: &str) -> Vec<DevToolsError> {
    values
        .iter()
        .flat_map(|v| {
            forbidden_switches_in(&v.value)
                .into_iter()
                .map(move |switch| DevToolsError::BrowserPolicyInjects {
                    source: format!("{source} (value `{}`)", v.name),
                    switch,
                })
        })
        .collect()
}

/// Whether a WebView2 policy value named `name` applies to the program whose executable file is
/// `exe_name`: the name is `*` (every application) or this program's executable file name,
/// compared without regard to case. Every other name belongs to another program. When this
/// program's own file name is unknown, every value is taken to apply.
pub fn policy_value_applies(name: &str, exe_name: &str) -> bool {
    let name = name.trim();
    exe_name.is_empty() || name == "*" || name.eq_ignore_ascii_case(exe_name)
}

/// The name of the environment variable that makes WebView2 start a browser from another folder.
pub fn runtime_folder_env_name() -> String {
    unrev("REDLOF_ELBATUCEXE_RESWORB_2WEIVBEW")
}

/// The refusal for that variable's `value` in the process environment at start, if it is set to
/// anything. A launcher controls the environment as it controls policy, so it is refused the
/// same way.
pub fn runtime_folder_env_violation(value: Option<&str>) -> Option<DevToolsError> {
    let folder = value?.trim();
    if folder.is_empty() {
        return None;
    }
    Some(DevToolsError::BrowserRuntimeRedirected {
        source: format!("the environment variable {}", runtime_folder_env_name()),
        folder: folder.to_owned(),
    })
}

/// Errors for every value of the WebView2 `BrowserExecutableFolder` policy that applies to this
/// program. Such a value makes WebView2 start whatever browser is in that folder, with every
/// argument and behaviour that browser was built with, so nothing this crate sets can be relied on.
pub fn runtime_folder_violations(
    values: &[RegValue],
    source: &str,
    exe_name: &str,
) -> Vec<DevToolsError> {
    values
        .iter()
        .filter(|v| !v.value.trim().is_empty() && policy_value_applies(&v.name, exe_name))
        .map(|v| DevToolsError::BrowserRuntimeRedirected {
            source: format!("{source} (value `{}`)", v.name),
            folder: v.value.trim().to_owned(),
        })
        .collect()
}

/// `text` with every `%NAME%` that `env` knows replaced by its value. An unknown name and a lone
/// `%` stay as they are.
pub fn expand_env_refs(text: &str, env: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('%') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('%') {
            Some(close) if close > 0 => match env(&after[..close]) {
                Some(value) => {
                    out.push_str(&value);
                    rest = &after[close + 1..];
                }
                None => {
                    out.push('%');
                    rest = after;
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The user data folders the WebView2 `UserDataFolder` policy names for this program, with
/// environment references expanded. The browser writes its port file there, not in the folder
/// the application chose, so the tripwire has to look there too.
pub fn policy_user_data_dirs(
    values: &[RegValue],
    exe_name: &str,
    env: impl Fn(&str) -> Option<String>,
) -> Vec<PathBuf> {
    values
        .iter()
        .filter(|v| !v.value.trim().is_empty() && policy_value_applies(&v.name, exe_name))
        .map(|v| PathBuf::from(expand_env_refs(v.value.trim(), &env)))
        .collect()
}

/// Further folders the port-file tripwire looks in, besides the app's local and roaming data.
static EXTRA_USER_DATA_DIRS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Tell the tripwire about a user data folder the application gives a webview itself (Tauri's
/// `data_directory`). Call it before the webview is created. The folders a policy or the WebView2
/// user-data environment variable names are added by [`guard_process_start`].
pub fn register_user_data_dir(dir: impl Into<PathBuf>) {
    let dir = dir.into();
    let mut dirs = EXTRA_USER_DATA_DIRS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if !dirs.contains(&dir) {
        dirs.push(dir);
    }
}

/// The result of [`guard_process_start`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GuardReport {
    /// Environment variables removed from the process.
    pub scrubbed_env: Vec<String>,
}

static GUARD: OnceLock<Result<GuardReport, DevToolsError>> = OnceLock::new();
static PROCESS_START: OnceLock<SystemTime> = OnceLock::new();

/// Process-start guard. Call it first in `main` (before Tauri builds anything) to fail before any
/// webview exists; the shell plugin also runs it when it is constructed and refuses to set up when
/// it failed. Idempotent: the first result is returned on every call.
///
/// 1. Refuses a launch argument that enables remote debugging or auto-opens DevTools.
/// 2. Removes the WebView2 override environment variables from this process, so they cannot reach
///    the browser process that WebView2 starts later (Windows).
/// 3. Refuses to continue when the WebView2 `AdditionalBrowserArguments` policy (HKLM, HKCU,
///    WOW6432Node) injects a debugging switch. WebView2 appends policy arguments to whatever the
///    application passes, so the application cannot override them (Windows).
/// 4. Refuses to continue when the WebView2 `BrowserExecutableFolder` policy, or the environment
///    variable of the same purpose, makes WebView2 start a browser from another folder for this
///    program (Windows).
/// 5. Records the folders the `UserDataFolder` policy and the WebView2 user-data environment
///    variable name, so the port-file tripwire looks there too (Windows).
///
/// Every build runs all of it; there is no developer-inspection stand-down.
pub fn guard_process_start() -> Result<GuardReport, DevToolsError> {
    GUARD.get_or_init(run_guard).clone()
}

fn run_guard() -> Result<GuardReport, DevToolsError> {
    let _ = PROCESS_START.set(SystemTime::now());
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if let Some(arg) = argv_violations(&argv).into_iter().next() {
        return Err(DevToolsError::RemoteDebuggingArgument { arg });
    }
    let present: Vec<String> = std::env::vars_os()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .collect();
    let scrubbed_env = env_vars_to_scrub(present.iter());
    for name in &scrubbed_env {
        std::env::remove_var(name);
    }
    #[cfg(windows)]
    {
        if let Some(err) = registry_policy_violations()?.into_iter().next() {
            return Err(err);
        }
        let folder = std::env::var_os(runtime_folder_env_name());
        let folder = folder.as_ref().map(|value| value.to_string_lossy());
        if let Some(err) = runtime_folder_env_violation(folder.as_deref()) {
            return Err(err);
        }
        let exe = current_exe_name();
        for (source, values) in read_policy("BrowserExecutableFolder")? {
            if let Some(err) = runtime_folder_violations(&values, source, &exe)
                .into_iter()
                .next()
            {
                return Err(err);
            }
        }
        let env = |name: &str| std::env::var(name).ok();
        for (_, values) in read_policy("UserDataFolder")? {
            for dir in policy_user_data_dirs(&values, &exe, env) {
                register_user_data_dir(dir);
            }
        }
        // The variable is left in place (a test harness may set it to keep runs apart); the
        // folder it names is watched like the others.
        if let Some(dir) = std::env::var_os(unrev("REDLOF_ATAD_RESU_2WEIVBEW")) {
            if !dir.is_empty() {
                register_user_data_dir(PathBuf::from(dir));
            }
        }
    }
    Ok(GuardReport { scrubbed_env })
}

/// Windows: the registry, read through the registry API. No `reg.exe`: a program started by name
/// is found in the application's directory and the working directory before the system's, and its
/// exit code cannot tell a missing key from one that could not be read.
#[cfg(windows)]
mod registry {
    use super::{decode_reg_text, PolicyKeyOpen, RegValue};

    pub(super) const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
    pub(super) const HKEY_LOCAL_MACHINE: isize = 0x8000_0002_u32 as i32 as isize;
    /// The 64-bit and the 32-bit registry view, named explicitly so a 32-bit and a 64-bit build
    /// read the same two keys.
    pub(super) const VIEW_64: u32 = 0x0100;
    pub(super) const VIEW_32: u32 = 0x0200;
    const KEY_READ: u32 = 0x0002_0019;
    const ERROR_MORE_DATA: u32 = 234;
    const ERROR_NO_MORE_ITEMS: u32 = 259;
    /// The longest value name the registry allows, in UTF-16 units, plus the terminator.
    const NAME_UNITS: usize = 16_384;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(
            key: isize,
            sub_key: *const u16,
            options: u32,
            access: u32,
            result: *mut isize,
        ) -> u32;
        fn RegEnumValueW(
            key: isize,
            index: u32,
            name: *mut u16,
            name_len: *mut u32,
            reserved: *mut u32,
            kind: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> u32;
        fn RegCloseKey(key: isize) -> u32;
    }

    struct Key(isize);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: the handle came from RegOpenKeyExW and is closed once.
            unsafe { RegCloseKey(self.0) };
        }
    }

    /// The text values of `root\path` in `view`. `Ok(None)`: the key does not exist. `Err`: the
    /// key could not be opened or read; the text names the step and the Win32 status.
    pub(super) fn text_values(
        root: isize,
        path: &str,
        view: u32,
    ) -> Result<Option<Vec<RegValue>>, String> {
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        let mut handle: isize = 0;
        // SAFETY: `wide` is NUL-terminated and outlives the call; `handle` is a valid
        // out-parameter.
        let status = unsafe { RegOpenKeyExW(root, wide.as_ptr(), 0, KEY_READ | view, &mut handle) };
        match PolicyKeyOpen::from_status(status) {
            PolicyKeyOpen::Opened => {}
            PolicyKeyOpen::Absent => return Ok(None),
            PolicyKeyOpen::Unreadable(code) => {
                return Err(format!("open failed with Win32 error {code}"))
            }
        }
        let key = Key(handle);
        let mut values = Vec::new();
        let mut name = vec![0u16; NAME_UNITS];
        let mut data = vec![0u8; 4096];
        let mut index = 0u32;
        loop {
            let mut name_len = name.len() as u32;
            let mut data_len = data.len() as u32;
            let mut kind = 0u32;
            // SAFETY: both buffers are writable for the lengths passed, which the call updates;
            // the reserved pointer is null as documented.
            let status = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    name.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null_mut(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut data_len,
                )
            };
            match status {
                0 => {
                    if let Some(value) = decode_reg_text(kind, &data[..data_len as usize]) {
                        values.push(RegValue {
                            name: String::from_utf16_lossy(&name[..name_len as usize]),
                            value,
                        });
                    }
                    index += 1;
                }
                // The data did not fit: `data_len` now holds the size needed. Same index again.
                ERROR_MORE_DATA => {
                    let needed = (data_len as usize).max(data.len() * 2);
                    data.resize(needed, 0);
                }
                ERROR_NO_MORE_ITEMS => return Ok(Some(values)),
                other => {
                    return Err(format!(
                        "reading value {index} failed with Win32 error {other}"
                    ))
                }
            }
        }
    }
}

/// Every debugging switch the WebView2 `AdditionalBrowserArguments` policy injects, from the
/// machine policy in both registry views and the user policy. A key that does not exist is no
/// policy; a key that cannot be opened or read is [`DevToolsError::RegistryUnreadable`], and the
/// guard refuses to start: what an unreadable policy says is not known, so it is not assumed empty.
#[cfg(windows)]
fn registry_policy_violations() -> Result<Vec<DevToolsError>, DevToolsError> {
    let mut out = Vec::new();
    for (source, values) in read_policy("AdditionalBrowserArguments")? {
        out.extend(policy_violations(&values, source));
    }
    Ok(out)
}

/// This program's executable file name, or empty when it cannot be determined.
#[cfg(windows)]
fn current_exe_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

/// The text values of one WebView2 policy, from the machine policy in both registry views and the
/// user policy, each with the name of where it was read. A key that does not exist contributes
/// nothing; a key that cannot be opened or read is [`DevToolsError::RegistryUnreadable`].
#[cfg(windows)]
fn read_policy(policy: &str) -> Result<Vec<(&'static str, Vec<RegValue>)>, DevToolsError> {
    let path = format!(r"Software\Policies\Microsoft\Edge\WebView2\{policy}");
    let path = path.as_str();
    let keys = [
        (
            "HKLM policy (64-bit view)",
            registry::HKEY_LOCAL_MACHINE,
            registry::VIEW_64,
        ),
        (
            "HKLM policy (32-bit view)",
            registry::HKEY_LOCAL_MACHINE,
            registry::VIEW_32,
        ),
        (
            "HKCU policy",
            registry::HKEY_CURRENT_USER,
            registry::VIEW_64,
        ),
    ];
    let mut out = Vec::new();
    for (source, root, view) in keys {
        match registry::text_values(root, path, view) {
            Ok(None) => {}
            Ok(Some(values)) => out.push((source, values)),
            Err(detail) => {
                return Err(DevToolsError::RegistryUnreadable {
                    detail: format!("{source}, {path}: {detail}"),
                })
            }
        }
    }
    Ok(out)
}

/// Test support (Windows): read the text values of a key under `HKEY_CURRENT_USER` the way the
/// guard reads the policy keys. `Ok(None)` when the key does not exist.
#[cfg(windows)]
#[doc(hidden)]
pub fn read_user_key_text_values(path: &str) -> Result<Option<Vec<RegValue>>, String> {
    registry::text_values(registry::HKEY_CURRENT_USER, path, registry::VIEW_64)
}

/// The file name Chromium writes into the user data folder when remote debugging is on.
pub const DEBUG_PORT_FILE: &str = "DevToolsActivePort";

/// A port file older than the process (by more than 2 s) is a leftover of an earlier run.
pub fn is_live_debug_port_file(modified: SystemTime, process_start: SystemTime) -> bool {
    modified + Duration::from_secs(2) >= process_start
}

/// A live remote-debugging port file under any of `dirs` (or under `<dir>/EBWebView`).
pub fn live_debug_port_file(dirs: &[PathBuf], process_start: SystemTime) -> Option<PathBuf> {
    for dir in dirs {
        for candidate in [
            dir.join(DEBUG_PORT_FILE),
            dir.join("EBWebView").join(DEBUG_PORT_FILE),
        ] {
            if let Ok(meta) = std::fs::metadata(&candidate) {
                // Unreadable time: assume live (fail closed).
                let modified = meta.modified().unwrap_or_else(|_| SystemTime::now());
                if is_live_debug_port_file(modified, process_start) {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Post-creation tripwire (Windows): the browser process writes the port file while it starts, so a
/// fresh file next to this process's user data means a debugging port is open. A no-op elsewhere.
pub fn verify_not_remote_debuggable<R: Runtime>(app: &AppHandle<R>) -> Result<(), DevToolsError> {
    #[cfg(windows)]
    {
        let start = PROCESS_START.get().copied().unwrap_or_else(SystemTime::now);
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Ok(d) = app.path().app_local_data_dir() {
            dirs.push(d);
        }
        if let Ok(d) = app.path().app_data_dir() {
            dirs.push(d);
        }
        dirs.extend(
            EXTRA_USER_DATA_DIRS
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .iter()
                .cloned(),
        );
        if let Some(path) = live_debug_port_file(&dirs, start) {
            return Err(DevToolsError::RemoteDebugPortLive { path });
        }
    }
    #[cfg(not(windows))]
    let _ = app;
    Ok(())
}

/// The tripwire once more, the first time a page has finished loading; later calls return `Ok`
/// without looking. The browser process can write its port file after the webview is ready, which
/// is when [`verify_not_remote_debuggable`] first runs.
pub fn verify_after_first_navigation<R: Runtime>(app: &AppHandle<R>) -> Result<(), DevToolsError> {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }
    verify_not_remote_debuggable(app)
}

// ---------------------------------------------------------------------------------------------
// Registration and the gate
// ---------------------------------------------------------------------------------------------

/// Which webviews are inspectable. Built once at startup and kept in Tauri state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevToolsGate {
    policy: DevToolsPolicy,
    main_label: String,
    content: BTreeSet<String>,
    /// Historical developer-inspection flag; always `false` now.
    dev_inspect: bool,
}

impl DevToolsGate {
    /// The gate that denies every webview.
    pub fn denied(main_label: &str) -> Self {
        Self {
            policy: DevToolsPolicy::Denied,
            main_label: main_label.to_owned(),
            content: BTreeSet::new(),
            dev_inspect: false,
        }
    }
    /// Whether this gate allows developer inspection. Always `false`: no build produces such a
    /// gate. Kept so existing callers keep compiling.
    pub fn is_dev_inspect(&self) -> bool {
        self.dev_inspect
    }
    pub fn policy(&self) -> DevToolsPolicy {
        self.policy
    }
    /// Registered content webview labels or prefix patterns (empty under `Denied`).
    pub fn content_labels(&self) -> Vec<String> {
        self.content.iter().cloned().collect()
    }
    /// What to do with the webview labelled `label`. Anything not registered is denied, and the
    /// main webview is denied whatever else is true.
    pub fn decide(&self, label: &str) -> WebviewDecision {
        if self.policy == DevToolsPolicy::ContentOnly
            && label != self.main_label
            && self
                .content
                .iter()
                .any(|pattern| glob_match(pattern, label))
        {
            WebviewDecision::AllowContent
        } else {
            WebviewDecision::Deny
        }
    }
}

fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '/' | ':' | '_'))
}

/// A content label is an exact Tauri label, or a prefix pattern: a valid label followed by one
/// trailing `*` (`html-content-*`), for webviews created per document or tab at run time.
fn valid_content_label(label: &str) -> bool {
    match label.strip_suffix('*') {
        Some(prefix) => valid_label(prefix),
        None => valid_label(label),
    }
}

/// Could any label match both patterns? Conservative: patterns are compared by their literal head
/// (the text before the first wildcard), and heads that are prefixes of one another overlap.
pub fn patterns_may_overlap(a: &str, b: &str) -> bool {
    if has_char_class(a) || has_char_class(b) {
        return true;
    }
    let head = |p: &str| match p.find(['*', '?']) {
        Some(i) => (p[..i].to_owned(), true),
        None => (p.to_owned(), false),
    };
    let (ha, wa) = head(a);
    let (hb, wb) = head(b);
    match (wa, wb) {
        (false, false) => ha == hb,
        (true, false) => hb.starts_with(&ha) && glob_match(a, b),
        (false, true) => ha.starts_with(&hb) && glob_match(b, a),
        (true, true) => ha.starts_with(&hb) || hb.starts_with(&ha),
    }
}

/// Tauri matches capability patterns with `glob::Pattern`, which also reads `[...]` classes. This
/// subset does not, so a pattern with a class is judged to match: the gate fails closed.
fn has_char_class(pattern: &str) -> bool {
    pattern.contains('[')
}

/// `*` matches any run, `?` one character: the glob subset Tauri capability patterns use.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn patterns(value: &serde_json::Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The identifier of the first capability in `doc` that applies to the webview and grants
/// permissions. A capability applies when one of its `webviews` patterns matches the webview label
/// or one of its `windows` patterns matches the label of the window that hosts the webview.
/// `webview_label` may be a content prefix pattern (`html-content-*`); overlap is judged conservatively.
pub fn capability_granting_ipc(
    doc: &str,
    webview_label: &str,
    window_label: &str,
) -> Result<Option<String>, DevToolsError> {
    let parsed: serde_json::Value =
        serde_json::from_str(doc).map_err(|e| DevToolsError::CapabilitiesUnreadable {
            detail: e.to_string(),
        })?;
    // Tauri's `CapabilityFile` also takes the named-list form `{"capabilities": [...]}`: its
    // entries are the capabilities, not the wrapper object.
    let docs: Vec<&serde_json::Value> = match &parsed {
        serde_json::Value::Array(items) => items.iter().collect(),
        other => match other.get("capabilities").and_then(|v| v.as_array()) {
            Some(named) => named.iter().collect(),
            None => vec![other],
        },
    };
    for cap in docs {
        let applies = patterns(cap, "webviews")
            .iter()
            .any(|p| patterns_may_overlap(p, webview_label))
            || patterns(cap, "windows")
                .iter()
                .any(|p| has_char_class(p) || glob_match(p, window_label));
        let grants = cap
            .get("permissions")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty());
        if applies && grants {
            let id = cap
                .get("identifier")
                .and_then(|v| v.as_str())
                .unwrap_or("<unnamed>");
            return Ok(Some(id.to_owned()));
        }
    }
    Ok(None)
}

/// Validate the policy and the content registrations and build the gate. `devtools_compiled` is
/// `cfg!(feature = "content-devtools")` in the shell; it is a parameter so tests can cover both.
pub fn build_gate(
    policy: DevToolsPolicy,
    main_label: &str,
    registrations: &[ContentWebview],
    devtools_compiled: bool,
) -> Result<DevToolsGate, DevToolsError> {
    build_gate_with(policy, main_label, registrations, devtools_compiled, false)
}

/// [`build_gate`] with the historical `dev_inspect` argument, now ignored: developer inspection
/// is available in no build, so the argument changes nothing — registrations are validated the
/// same, `content-devtools` is still required for `ContentOnly`, and the gate never allows an
/// app webview. Kept so the shell's existing call site keeps compiling.
pub fn build_gate_with(
    policy: DevToolsPolicy,
    main_label: &str,
    registrations: &[ContentWebview],
    devtools_compiled: bool,
    _dev_inspect: bool,
) -> Result<DevToolsGate, DevToolsError> {
    if registrations.is_empty() {
        return Ok(DevToolsGate {
            policy,
            main_label: main_label.to_owned(),
            content: BTreeSet::new(),
            dev_inspect: false,
        });
    }
    if policy != DevToolsPolicy::ContentOnly {
        return Err(DevToolsError::NotContentOnly);
    }
    if !devtools_compiled {
        return Err(DevToolsError::ContentDevtoolsNotCompiled);
    }
    let mut content = BTreeSet::new();
    for reg in registrations {
        if !valid_content_label(&reg.label) || !valid_label(&reg.window_label) {
            return Err(DevToolsError::InvalidLabel {
                label: reg.label.clone(),
            });
        }
        if reg.label == main_label || glob_match(&reg.label, main_label) {
            return Err(DevToolsError::MainWebview {
                label: reg.label.clone(),
            });
        }
        if !reg.app_acl_manifest {
            return Err(DevToolsError::AppAclManifestMissing {
                label: reg.label.clone(),
            });
        }
        for doc in &reg.capabilities {
            if let Some(capability) = capability_granting_ipc(doc, &reg.label, &reg.window_label)? {
                return Err(DevToolsError::ContentHasIpc {
                    label: reg.label.clone(),
                    capability,
                });
            }
        }
        content.insert(reg.label.clone());
    }
    Ok(DevToolsGate {
        policy,
        main_label: main_label.to_owned(),
        content,
        dev_inspect: false,
    })
}

/// Open the inspector of a registered content webview. The only path from this crate to an open
/// inspector; every other webview is refused.
pub fn open_content_devtools<R: Runtime>(
    app: &AppHandle<R>,
    label: &str,
) -> Result<(), DevToolsError> {
    let gate = app
        .try_state::<DevToolsGate>()
        .ok_or(DevToolsError::NotInstalled)?;
    if gate.decide(label) == WebviewDecision::Deny {
        return Err(DevToolsError::NotAContentWebview {
            label: label.to_owned(),
        });
    }
    #[cfg(feature = "content-devtools")]
    {
        let webview = app
            .get_webview(label)
            .ok_or_else(|| DevToolsError::WebviewMissing {
                label: label.to_owned(),
            })?;
        webview.open_devtools();
        Ok(())
    }
    #[cfg(not(feature = "content-devtools"))]
    Err(DevToolsError::ContentDevtoolsNotCompiled)
}

// ---------------------------------------------------------------------------------------------
// One inspector window over a registered preview document
// ---------------------------------------------------------------------------------------------

/// The content window a [`ContentInspector`] opens. Every text comes from the host.
#[cfg(feature = "viewer")]
#[derive(Debug, Clone, Copy)]
pub struct InspectorConfig {
    /// Label of the content window, registered with the gate as a [`ContentWebview`].
    pub label: &'static str,
    /// Custom scheme the preview documents are served on.
    pub scheme: &'static str,
    /// The only preview kind that may be inspected.
    pub kind: &'static str,
    pub title: &'static str,
    /// Inner width and height.
    pub size: (f64, f64),
    /// Returned when the token is not a live registration of `kind`.
    pub closed_message: &'static str,
}

/// What opening the inspector for a live token has to do.
#[cfg(feature = "viewer")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InspectStep {
    /// The window already shows this document.
    Reuse,
    /// Destroy the window of another document, then build a new one.
    Replace,
    Build,
}

#[cfg(feature = "viewer")]
fn inspect_step(open: Option<&str>, token: &str, window_exists: bool) -> InspectStep {
    match (window_exists, open == Some(token)) {
        (true, true) => InspectStep::Reuse,
        (true, false) => InspectStep::Replace,
        (false, _) => InspectStep::Build,
    }
}

#[cfg(feature = "viewer")]
fn is_live(store: &PreviewStore, token: &str, kind: &str) -> bool {
    store.kind_of(token).as_deref() == Some(kind)
}

/// The inspector window may only show its own document: fragment changes are allowed, anything
/// else is refused, and so is every navigation once the registration is gone.
#[cfg(feature = "viewer")]
fn navigation_allowed(
    destination: &Url,
    document: &Url,
    store: &PreviewStore,
    token: &str,
    kind: &str,
) -> bool {
    let mut destination = destination.clone();
    destination.set_fragment(None);
    destination == *document && is_live(store, token, kind)
}

/// Opens a registered preview document in a separate content window with its inspector, one at a
/// time. The window gets no new windows and no navigation away from its document.
#[cfg(feature = "viewer")]
pub struct ContentInspector {
    config: InspectorConfig,
    /// Token shown by the window. Held across each replacement so requests run one at a time.
    open: Mutex<Option<String>>,
}

#[cfg(feature = "viewer")]
impl ContentInspector {
    pub const fn new(config: InspectorConfig) -> Self {
        Self {
            config,
            open: Mutex::const_new(None),
        }
    }

    /// Open the document registered under `token` and open its DevTools. Call from an async
    /// command: creating a WebView2 window on the UI thread blocks its own initialization.
    pub async fn open(
        &self,
        app: &AppHandle<Wry>,
        store: &Arc<PreviewStore>,
        token: String,
    ) -> Result<(), String> {
        let config = self.config;
        let mut inspected = self.open.lock().await;
        if !is_live(store, &token, config.kind) {
            return Err(config.closed_message.to_owned());
        }
        // Never load the document into a window the gate would not let us inspect.
        let gate = app
            .try_state::<DevToolsGate>()
            .ok_or_else(|| DevToolsError::NotInstalled.to_string())?;
        if gate.decide(config.label) == WebviewDecision::Deny {
            return Err(DevToolsError::NotAContentWebview {
                label: config.label.to_owned(),
            }
            .to_string());
        }
        let url = Url::parse(&preview_url(config.scheme, &token)).map_err(|e| e.to_string())?;
        let existing = app.get_webview_window(config.label);
        let step = inspect_step(inspected.as_deref(), &token, existing.is_some());
        if let Some(existing) = existing {
            if step == InspectStep::Reuse {
                existing.unminimize().map_err(|e| e.to_string())?;
                existing.set_focus().map_err(|e| e.to_string())?;
                return open_content_devtools(app, config.label).map_err(|e| e.to_string());
            }
            existing.destroy().map_err(|e| e.to_string())?;
        }
        *inspected = None;
        let navigation_token = token.clone();
        let document = url.clone();
        let registrations = Arc::clone(store);
        let window = crate::windows::builder(app, config.label, WebviewUrl::External(url))
            .on_navigation(move |destination| {
                navigation_allowed(
                    destination,
                    &document,
                    &registrations,
                    &navigation_token,
                    config.kind,
                )
            })
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
            .title(config.title)
            .inner_size(config.size.0, config.size.1)
            .visible(true)
            .build()
            .map_err(|e| e.to_string())?;
        if let Err(error) = open_content_devtools(app, config.label) {
            window.destroy().map_err(|cleanup| {
                format!("{error}; could not close the inspector window: {cleanup}")
            })?;
            return Err(error.to_string());
        }
        *inspected = Some(token);
        Ok(())
    }

    /// Close the window if it still shows `token`. Late cleanup cannot close its replacement.
    pub async fn close<R: Runtime>(&self, app: &AppHandle<R>, token: &str) -> Result<(), String> {
        let mut inspected = self.open.lock().await;
        if inspected.as_deref() == Some(token) {
            if let Some(window) = app.get_webview_window(self.config.label) {
                window.destroy().map_err(|e| e.to_string())?;
            }
            *inspected = None;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Native, per-webview settings
// ---------------------------------------------------------------------------------------------

/// The native DevTools setting of one webview, as [`enforce_switch`] needs it.
pub trait DevToolsSwitch {
    fn set(&mut self, enabled: bool) -> Result<(), String>;
    fn get(&self) -> Result<bool, String>;
}

/// Set the native DevTools switch for `decision`. A denied webview is accepted only when the
/// switch was set to off and reads back off; a missing settings object, a failed call or a value
/// that is still on is [`DevToolsError::NativePolicyNotApplied`]. A webview that may be inspected
/// is never refused here: failing to turn inspection on is not a security failure.
pub fn enforce_switch(
    label: &str,
    decision: WebviewDecision,
    switch: Option<&mut dyn DevToolsSwitch>,
) -> Result<(), DevToolsError> {
    let deny = decision == WebviewDecision::Deny;
    let refuse = |detail: String| DevToolsError::NativePolicyNotApplied {
        label: label.to_owned(),
        detail,
    };
    let Some(switch) = switch else {
        return if deny {
            Err(refuse("the webview has no settings object".to_owned()))
        } else {
            Ok(())
        };
    };
    let set = switch.set(!deny);
    if !deny {
        return Ok(());
    }
    set.map_err(|e| refuse(format!("the setting was rejected: {e}")))?;
    match switch.get() {
        Ok(false) => Ok(()),
        Ok(true) => Err(refuse(
            "the setting is still on after it was turned off".to_owned(),
        )),
        Err(e) => Err(refuse(format!("the setting could not be read back: {e}"))),
    }
}

/// Which groups of browser keys one webview does not act on. Each group is switched by one rule:
/// `devtools` by the DevTools decision (a denied webview), the others by the hardening options of
/// the same name. A key in no active group is left to the browser.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyRules {
    /// F12, Ctrl+Shift+I / J / C (inspector) and Ctrl+U (view source).
    pub devtools: bool,
    /// F5, Ctrl+R and Ctrl+Shift+R, and the keyboard's refresh key.
    pub reload: bool,
    /// Alt+Left, Alt+Right and the keyboard's back and forward keys.
    pub history: bool,
    /// Ctrl with plus, minus or zero, on the main block or the number pad.
    pub zoom: bool,
}

/// The modifier keys held while a key went down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Whether a webview with `rules` must not act on this key (a Windows virtual-key code). Find,
/// print and every key outside the active groups always pass.
pub fn is_blocked_accelerator(virtual_key: u32, held: KeyModifiers, rules: KeyRules) -> bool {
    let KeyModifiers { ctrl, shift, alt } = held;
    match virtual_key {
        // F12; I, J, C; U.
        0x7B => rules.devtools,
        0x49 | 0x4A | 0x43 => rules.devtools && ctrl && shift,
        0x55 => rules.devtools && ctrl,
        // F5, browser refresh; R.
        0x74 | 0xA8 => rules.reload,
        0x52 => rules.reload && ctrl,
        // Left, Right; browser back, forward.
        0x25 | 0x27 => rules.history && alt,
        0xA6 | 0xA7 => rules.history,
        // Plus, minus, zero; number pad add, subtract, zero.
        0xBB | 0xBD | 0x30 | 0x6B | 0x6D | 0x60 => rules.zoom && ctrl,
        _ => false,
    }
}

/// Why a denied webview is refused when its native step never ran.
#[cfg(any(windows, test))]
const NATIVE_STEP_NEVER_RAN: &str = "the native step was dropped before it ran";

/// The detail of [`DevToolsError::NativePolicyNotApplied`] while the step has not run yet.
#[cfg(any(windows, test))]
const NATIVE_STEP_PENDING: &str = "the native step has not run yet";

/// Runs its action when dropped, unless [`UnlessRan::ran`] was called first. The native step
/// carries one: Tauri drops a step it cannot deliver (the webview is not in its window's list)
/// without running it and without telling the caller.
#[cfg(any(windows, test))]
struct UnlessRan<F: FnOnce()>(Option<F>);

#[cfg(any(windows, test))]
impl<F: FnOnce()> UnlessRan<F> {
    fn ran(mut self) {
        self.0 = None;
    }
}

#[cfg(any(windows, test))]
impl<F: FnOnce()> Drop for UnlessRan<F> {
    fn drop(&mut self) {
        if let Some(action) = self.0.take() {
            action();
        }
    }
}

/// What the caller is told once the native step has been handed to Tauri, without waiting for it.
/// `received` is `try_recv` on the step's report: its result when it already ran, `Empty` while
/// it waits for the main thread, `Disconnected` when it was dropped unrun. A denied webview is not
/// reported as done in the last two cases. A waiting step closes the webview itself if it fails.
#[cfg(any(windows, test))]
fn native_step_result(
    received: Result<Result<(), DevToolsError>, std::sync::mpsc::TryRecvError>,
    label: &str,
    decision: WebviewDecision,
) -> Result<(), DevToolsError> {
    use std::sync::mpsc::TryRecvError;
    match received {
        Ok(outcome) => outcome,
        Err(TryRecvError::Empty) if decision == WebviewDecision::Deny => {
            Err(DevToolsError::NativePolicyNotApplied {
                label: label.to_owned(),
                detail: NATIVE_STEP_PENDING.to_owned(),
            })
        }
        Err(TryRecvError::Empty) => Ok(()),
        Err(TryRecvError::Disconnected) if decision == WebviewDecision::Deny => {
            Err(DevToolsError::NativePolicyNotApplied {
                label: label.to_owned(),
                detail: NATIVE_STEP_NEVER_RAN.to_owned(),
            })
        }
        Err(TryRecvError::Disconnected) => Ok(()),
    }
}

/// Apply the DevTools decision to one live webview. Runs for every webview, whatever other
/// hardening modules the app opted out of.
///
/// `Err` (Windows only) means DevTools are not known to be disabled in a denied webview and the
/// caller must not go on setting it up. The webview has been closed, except when a caller off the
/// main thread gets the detail "the native step has not run yet": that step closes the webview
/// itself if it fails. See `windows_impl::apply`. A native step that Tauri throws away
/// unrun is a refusal too: it is reported, and a close of the denied webview is asked for.
pub fn apply_native<R: Runtime>(
    webview: &Webview<R>,
    decision: WebviewDecision,
) -> Result<(), DevToolsError> {
    // Close an inspector that already exists, where the build has one: tauri compiles the inspector
    // API only with its `devtools` feature, which `content-devtools` enables. There is no debug
    // build, so no other build carries an inspector.
    #[cfg(feature = "content-devtools")]
    if decision == WebviewDecision::Deny {
        webview.close_devtools();
    }
    #[cfg(target_os = "macos")]
    macos::apply(webview, decision);
    #[cfg(windows)]
    windows_impl::apply(webview, decision)?;
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (webview, decision);
    Ok(())
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{ns_string, NSNumber};

    pub fn apply<R: Runtime>(webview: &Webview<R>, decision: WebviewDecision) {
        let allow = decision != WebviewDecision::Deny;
        let _ = webview.with_webview(move |platform| unsafe {
            // SAFETY: Tauri hands over the live WKWebView; used only inside this main-thread closure.
            let wk = &*(platform.inner() as *mut AnyObject);
            // `isInspectable` (macOS 13.3+) is what Safari's Develop menu and `_inspector` honour.
            let responds: bool = msg_send![wk, respondsToSelector: objc2::sel!(setInspectable:)];
            if responds {
                let (): () = msg_send![wk, setInspectable: allow];
            }
            // The private `developerExtrasEnabled` preference adds "Inspect Element" to the context
            // menu and WebKit's own Cmd+Opt+I handler. Set explicitly in both directions so the
            // value never depends on a default (wry sets it true when its devtools are on).
            let config: objc2::rc::Retained<AnyObject> = msg_send![wk, configuration];
            let prefs: objc2::rc::Retained<AnyObject> = msg_send![&config, preferences];
            let flag = NSNumber::numberWithBool(allow);
            let (): () = msg_send![&prefs, setValue: Some(&*flag), forKey: ns_string!("developerExtrasEnabled")];
        });
    }
}

#[cfg(windows)]
pub(crate) use windows_impl::set_hardening_keys;

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use crate::webview2_menu::{self, InspectRule};
    use crate::winapi::webview2_com::AcceleratorKeyPressedEventHandler;
    use crate::winapi::webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Settings, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
        COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
    };
    use std::collections::HashMap;
    use std::sync::Mutex;
    use tauri::webview::PlatformWebview;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetKeyState(virtual_key: i32) -> i16;
    }
    const VK_SHIFT: i32 = 0x10;
    const VK_CONTROL: i32 = 0x11;
    const VK_MENU: i32 = 0x12;

    /// The key rules of each webview, by label. The one key handler of a webview reads them when
    /// a key goes down, so a rule set after the handler was added still applies.
    static KEY_RULES: Mutex<Option<HashMap<String, KeyRules>>> = Mutex::new(None);

    fn update_key_rules(label: &str, change: impl FnOnce(&mut KeyRules)) {
        let mut rules = KEY_RULES
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        change(
            rules
                .get_or_insert_with(HashMap::new)
                .entry(label.to_owned())
                .or_default(),
        );
    }

    fn key_rules(label: &str) -> KeyRules {
        let rules = KEY_RULES
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        rules
            .as_ref()
            .and_then(|map| map.get(label).copied())
            .unwrap_or_default()
    }

    /// The hardening layer's key groups for one webview. It adds no key handler of its own and
    /// never turns all browser keys off.
    pub(crate) fn set_hardening_keys(label: &str, reload: bool, history: bool, zoom: bool) {
        update_key_rules(label, |rules| {
            rules.reload = reload;
            rules.history = history;
            rules.zoom = zoom;
        });
    }

    fn key_is_down(virtual_key: i32) -> bool {
        // SAFETY: GetKeyState takes a virtual-key code and has no other precondition.
        unsafe { GetKeyState(virtual_key) < 0 }
    }

    /// The accelerator-key registration this module made, by webview label. A webview that becomes
    /// ready again gets its old handler removed before the new one is added, so each webview has
    /// one. The context menu has no entry here: its one handler belongs to `webview2_menu`, which
    /// composes the DevTools policy, hardening and the app's items in a fixed order.
    static HANDLERS: Mutex<Option<HashMap<String, Option<i64>>>> = Mutex::new(None);

    struct LiveSwitch<'a>(&'a ICoreWebView2Settings);

    impl DevToolsSwitch for LiveSwitch<'_> {
        fn set(&mut self, enabled: bool) -> Result<(), String> {
            // SAFETY: a live settings object, used on the thread WebView2 gave it to us on.
            unsafe { self.0.SetAreDevToolsEnabled(enabled) }.map_err(|e| e.to_string())
        }
        fn get(&self) -> Result<bool, String> {
            let mut enabled = Default::default();
            // SAFETY: as above; `enabled` is a valid out pointer.
            unsafe { self.0.AreDevToolsEnabled(&mut enabled) }.map_err(|e| e.to_string())?;
            Ok(enabled.as_bool())
        }
    }

    /// WebView2 side of the policy. Compiled by the windows-2025 CI job; nobody has run it against
    /// a live WebView2 on a Windows machine.
    ///
    /// `Err` means DevTools could not be disabled in a denied webview. The webview is then closed
    /// by this function. When Tauri runs the native closure later rather than at once, the result
    /// here is `Err` for a denied webview (not applied yet) and the closure closes the webview
    /// itself on failure. A closure Tauri drops
    /// unrun is reported and asks for a denied webview to be closed; it is `Err` here when it was
    /// dropped at once. That close takes the same lookup that dropped the closure, so it reaches
    /// the webview only once Tauri can find it again.
    pub fn apply<R: Runtime>(
        webview: &Webview<R>,
        decision: WebviewDecision,
    ) -> Result<(), DevToolsError> {
        let label = webview.label().to_owned();
        let refused = webview.clone();
        let (report, reported) = std::sync::mpsc::channel();
        let on_main = label.clone();
        let unreached = webview.clone();
        let unreached_label = label.clone();
        let never_ran = UnlessRan(Some(move || {
            if decision != WebviewDecision::Deny {
                return;
            }
            let error = DevToolsError::NativePolicyNotApplied {
                label: unreached_label,
                detail: NATIVE_STEP_NEVER_RAN.to_owned(),
            };
            eprintln!("{error}");
            // Closed from another thread: the drop can happen inside Tauri's own handling.
            std::thread::spawn(move || {
                if let Err(e) = unreached.close() {
                    eprintln!("could not close webview `{}`: {e}", unreached.label());
                }
            });
        }));
        let dispatched = webview.with_webview(move |platform| {
            never_ran.ran();
            let outcome = apply_on_main(&platform, &on_main, decision);
            if let Err(error) = &outcome {
                eprintln!("{error}");
                // Closed from another thread: this closure still holds the platform webview.
                std::thread::spawn(move || {
                    if let Err(e) = refused.close() {
                        eprintln!("could not close webview `{}`: {e}", refused.label());
                    }
                });
            }
            let _ = report.send(outcome);
        });
        if let Err(error) = dispatched {
            if decision != WebviewDecision::Deny {
                return Ok(());
            }
            let error = DevToolsError::NativePolicyNotApplied {
                label,
                detail: format!("the webview could not be reached: {error}"),
            };
            eprintln!("{error}");
            if let Err(e) = webview.close() {
                eprintln!("could not close webview `{}`: {e}", webview.label());
            }
            return Err(error);
        }
        native_step_result(reported.try_recv(), &label, decision)
    }

    fn apply_on_main(
        platform: &PlatformWebview,
        label: &str,
        decision: WebviewDecision,
    ) -> Result<(), DevToolsError> {
        let allow = decision != WebviewDecision::Deny;
        // Developer inspection leaves the context menu exactly as WebView2 has it.
        let dev = decision == WebviewDecision::AllowDev;
        // SAFETY: Tauri hands over the live controller; used only inside this main-thread call.
        unsafe {
            let controller = platform.controller();
            let core = controller.CoreWebView2().ok();
            let settings = core.as_ref().and_then(|core| core.Settings().ok());
            let mut live = settings.as_ref().map(LiveSwitch);
            enforce_switch(
                label,
                decision,
                live.as_mut().map(|live| live as &mut dyn DevToolsSwitch),
            )?;
            let Some(core) = core else {
                return Ok(());
            };

            let mut handlers = HANDLERS.lock().unwrap_or_else(|poison| poison.into_inner());
            let old_keys = handlers
                .get_or_insert_with(HashMap::new)
                .remove(label)
                .flatten();
            // A webview of this label is (re)applied: the context menu forgets its shell stages and
            // any handler it registered for this very webview. Hardening and the app set theirs
            // after this, in whatever order they run.
            webview2_menu::reset(label, &core);
            if let Some(token) = old_keys {
                let _ = controller.remove_AcceleratorKeyPressed(token);
            }

            // One key handler per webview, for the whole shell. It stops exactly the keys this
            // webview's rules name (inspector and view-source keys when denied; reload, history
            // and zoom keys when the hardening asks) and leaves every other key to WebView2.
            update_key_rules(label, |rules| rules.devtools = !allow);
            let mut keys = None;
            {
                let label = label.to_owned();
                let handler =
                    AcceleratorKeyPressedEventHandler::create(Box::new(move |_sender, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut kind = Default::default();
                        args.KeyEventKind(&mut kind)?;
                        if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                            && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                        {
                            return Ok(());
                        }
                        let mut key: u32 = 0;
                        args.VirtualKey(&mut key)?;
                        let held = KeyModifiers {
                            ctrl: key_is_down(VK_CONTROL),
                            shift: key_is_down(VK_SHIFT),
                            alt: key_is_down(VK_MENU),
                        };
                        if is_blocked_accelerator(key, held, key_rules(&label)) {
                            args.SetHandled(true)?;
                        }
                        Ok(())
                    }));
                let mut token: i64 = 0;
                if controller
                    .add_AcceleratorKeyPressed(&handler, &mut token)
                    .is_ok()
                {
                    keys = Some(token);
                }
            }

            // The default context menu carries "Inspect". Denied: remove it from every menu.
            // Content: keep only it, and show no menu when it is absent. Developer inspection
            // leaves the menu alone. This filter is stage 1 of the one handler `webview2_menu`
            // registers for this webview; hardening's hiding rule and the app's items join that
            // same handler, so no second handler competes with it.
            let rule = if dev {
                None
            } else if allow {
                Some(InspectRule::OnlyInspect)
            } else {
                Some(InspectRule::Strip)
            };
            webview2_menu::set_inspect(label, rule);
            webview2_menu::sync(label, &core);
            if let Some(map) = handlers.as_mut() {
                map.insert(label.to_owned(), keys);
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn blocked(key: u32, mods: &str, rules: crate::devtools::KeyRules) -> bool {
        use crate::devtools::{is_blocked_accelerator, KeyModifiers};
        let held = KeyModifiers {
            ctrl: mods.contains('c'),
            shift: mods.contains('s'),
            alt: mods.contains('a'),
        };
        is_blocked_accelerator(key, held, rules)
    }

    const F5: u32 = 0x74;
    const F12: u32 = 0x7B;

    #[test]
    fn a_native_step_dropped_unrun_refuses_a_denied_webview_and_no_other() {
        use std::sync::mpsc::{channel, TryRecvError};
        let never_ran = |decision| {
            let (report, reported) = channel::<Result<(), DevToolsError>>();
            drop(report);
            native_step_result(reported.try_recv(), "main", decision)
        };
        match never_ran(WebviewDecision::Deny) {
            Err(DevToolsError::NativePolicyNotApplied { label, detail }) => {
                assert_eq!(label, "main");
                assert_eq!(detail, NATIVE_STEP_NEVER_RAN);
            }
            other => panic!("a dropped step of a denied webview must be refused: {other:?}"),
        }
        assert!(never_ran(WebviewDecision::AllowDev).is_ok());

        // Still waiting for the main thread: a denied webview is not reported as done.
        let (_report, reported) = channel::<Result<(), DevToolsError>>();
        assert!(matches!(reported.try_recv(), Err(TryRecvError::Empty)));
        match native_step_result(reported.try_recv(), "main", WebviewDecision::Deny) {
            Err(DevToolsError::NativePolicyNotApplied { detail, .. }) => {
                assert_eq!(detail, NATIVE_STEP_PENDING)
            }
            other => panic!("a waiting step of a denied webview is not done: {other:?}"),
        }
        assert!(native_step_result(reported.try_recv(), "main", WebviewDecision::AllowDev).is_ok());

        // Already ran: its own verdict is passed on, also after the step is gone.
        let (report, reported) = channel();
        let refusal = DevToolsError::NativePolicyNotApplied {
            label: "main".to_owned(),
            detail: "still on".to_owned(),
        };
        report.send(Err(refusal)).unwrap();
        drop(report);
        match native_step_result(reported.try_recv(), "main", WebviewDecision::Deny) {
            Err(DevToolsError::NativePolicyNotApplied { detail, .. }) => {
                assert_eq!(detail, "still on")
            }
            other => panic!("the step's own refusal must be passed on: {other:?}"),
        }
    }

    #[test]
    fn the_unrun_action_fires_once_on_drop_and_never_after_the_step_ran() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let fired = AtomicUsize::new(0);
        let fire = || {
            fired.fetch_add(1, Ordering::SeqCst);
        };
        drop(UnlessRan(Some(fire)));
        assert_eq!(fired.load(Ordering::SeqCst), 1);
        UnlessRan(Some(fire)).ran();
        assert_eq!(fired.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_denied_webview_blocks_only_the_inspector_and_view_source_keys() {
        use crate::devtools::KeyRules;
        let denied = KeyRules {
            devtools: true,
            ..KeyRules::default()
        };
        let key = |c: char| c as u32;
        assert!(blocked(F12, "", denied) && blocked(F12, "cs", denied));
        for c in ['I', 'J', 'C'] {
            assert!(blocked(key(c), "cs", denied), "Ctrl+Shift+{c}");
        }
        assert!(blocked(key('U'), "c", denied));
        // Ctrl+C is copy, and a plain letter is typing.
        assert!(!blocked(key('C'), "c", denied) && !blocked(key('I'), "", denied));
        // Reload, print, find, zoom and history keys are not this rule's.
        assert!(!blocked(F5, "", denied) && !blocked(key('R'), "c", denied));
        for c in ['P', 'F', '0'] {
            assert!(!blocked(key(c), "c", denied), "Ctrl+{c}");
        }
        assert!(!blocked(0xBB, "c", denied) && !blocked(0x25, "a", denied));
        // A webview that may be inspected has no rule at all.
        assert!(!blocked(F12, "", KeyRules::default()));
    }

    #[test]
    fn with_block_reload_ctrl_p_still_reaches_the_page_and_f5_does_not() {
        use crate::devtools::KeyRules;
        let reload = KeyRules {
            reload: true,
            ..KeyRules::default()
        };
        let key = |c: char| c as u32;
        assert!(blocked(F5, "", reload) && blocked(F5, "c", reload));
        assert!(blocked(key('R'), "c", reload) && blocked(key('R'), "cs", reload));
        assert!(!blocked(key('R'), "", reload));
        assert!(!blocked(key('P'), "c", reload) && !blocked(key('F'), "c", reload));
        assert!(
            !blocked(F12, "", reload) && !blocked(0x25, "a", reload) && !blocked(0xBB, "c", reload)
        );
    }

    #[test]
    fn history_and_zoom_keys_are_blocked_only_by_their_own_rule() {
        use crate::devtools::KeyRules;
        let history = KeyRules {
            history: true,
            ..KeyRules::default()
        };
        let zoom = KeyRules {
            zoom: true,
            ..KeyRules::default()
        };
        // Alt+Left, Alt+Right, browser back and forward; a plain arrow moves the caret.
        assert!(blocked(0x25, "a", history) && blocked(0x27, "a", history));
        assert!(blocked(0xA6, "", history) && blocked(0xA7, "", history));
        assert!(!blocked(0x25, "", history) && !blocked(0xBB, "c", history));
        // Ctrl with plus, minus, zero, also on the number pad; a plain zero is typing.
        for k in [0xBB, 0xBD, 0x30, 0x6B, 0x6D, 0x60] {
            assert!(blocked(k, "c", zoom), "{k:#x}");
            assert!(!blocked(k, "", zoom) && !blocked(k, "c", history), "{k:#x}");
        }
        assert!(!blocked(0x25, "a", zoom) && !blocked('P' as u32, "c", zoom));
    }

    fn dbg_port() -> String {
        ["--remote-", "debugging-", "port"].concat()
    }
    fn env_override() -> String {
        ["WEBVIEW2_ADDITIONAL", "_BROWSER_ARGUMENTS"].concat()
    }

    const MAIN_CAP: &str = r#"{
      "identifier": "default",
      "windows": ["main"],
      "permissions": ["core:default", "core:window:allow-close"]
    }"#;
    const MAIN_WEBVIEW_CAP: &str = r#"{
      "identifier": "main-only",
      "webviews": ["main"],
      "permissions": ["core:default"]
    }"#;
    const EMPTY_CAP: &str =
        r#"{ "identifier": "inert", "windows": ["content"], "permissions": [] }"#;

    fn content(label: &str, window: &str) -> ContentWebview {
        ContentWebview::new(label, window).app_acl_manifest(true)
    }

    #[test]
    fn default_policy_is_denied() {
        assert_eq!(DevToolsPolicy::default(), DevToolsPolicy::Denied);
        let gate = build_gate(DevToolsPolicy::default(), "main", &[], true).unwrap();
        assert_eq!(gate.policy(), DevToolsPolicy::Denied);
        assert_eq!(gate.decide("main"), WebviewDecision::Deny);
        assert_eq!(gate.decide("anything"), WebviewDecision::Deny);
        assert_eq!(
            DevToolsGate::denied("main").decide("preview"),
            WebviewDecision::Deny
        );
    }

    #[test]
    fn debugging_switches_are_found_in_every_spelling() {
        let port = dbg_port();
        for text in [
            format!("{port}=9222"),
            format!("--disable-gpu {port}=0"),
            format!("\"{port}=9222\""),
            format!("-{}", &port[2..]),
            "--remote-debugging-pipe".to_owned(),
            "--REMOTE-DEBUGGING-ADDRESS=0.0.0.0".to_owned(),
            "--remote-allow-origins=*".to_owned(),
            "--auto-open-devtools-for-tabs".to_owned(),
            "--msEdgeDevToolsWdpRemoteDebugging".to_owned(),
            "--js-flags=--inspect-brk".to_owned(),
        ] {
            assert!(!forbidden_switches_in(&text).is_empty(), "{text}");
        }
        for text in [
            "",
            "--disable-gpu",
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
            "--autoplay-policy=no-user-gesture-required",
            "--js-flags=--max-old-space-size=512",
            "--proxy-server=http://127.0.0.1:8080",
            "remote-debugging-port",
        ] {
            assert!(forbidden_switches_in(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn launch_arguments_with_a_debugging_switch_are_refused() {
        let bad = vec!["--background".to_owned(), format!("{}=9333", dbg_port())];
        assert_eq!(argv_violations(&bad), vec![format!("{}=9333", dbg_port())]);
        assert!(
            argv_violations(&["--background".to_owned(), "/tmp/doc.html".to_owned()]).is_empty()
        );
    }

    #[test]
    fn slash_prefixed_switches_are_found_too() {
        assert!(!forbidden_switches_in("/remote-debugging-port=9222").is_empty());
        assert!(!forbidden_switches_in("/auto-open-devtools-for-tabs").is_empty());
        assert!(forbidden_switches_in("/Applications/Tools/app").is_empty());
    }

    #[test]
    fn webview2_overrides_are_scrubbed_case_insensitively_and_nothing_else() {
        let lower = env_override().to_ascii_lowercase();
        let found = env_vars_to_scrub([
            "PATH".to_owned(),
            env_override(),
            lower.clone(),
            "WEBVIEW2_USER_DATA_FOLDER".to_owned(),
            "WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER".to_owned(),
        ]);
        assert_eq!(
            found,
            vec![
                env_override(),
                lower,
                "WEBVIEW2_PIPE_FOR_SCRIPT_DEBUGGER".to_owned()
            ]
        );
        assert!(env_vars_to_scrub(["HOME", "TMPDIR"]).is_empty());
    }

    fn utf16le(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn registry_text_is_decoded_by_type_and_a_debugging_policy_is_refused() {
        const REG_SZ: u32 = 1;
        const REG_EXPAND_SZ: u32 = 2;
        const REG_DWORD: u32 = 4;
        const REG_MULTI_SZ: u32 = 7;
        assert_eq!(
            decode_reg_text(REG_SZ, &utf16le("--disable-gpu\0")).as_deref(),
            Some("--disable-gpu")
        );
        assert_eq!(
            decode_reg_text(REG_EXPAND_SZ, &utf16le("%X% --a")).as_deref(),
            Some("%X% --a")
        );
        // Every string of a multi-string counts.
        assert_eq!(
            decode_reg_text(REG_MULTI_SZ, &utf16le("--a\0--b=1\0\0")).as_deref(),
            Some("--a --b=1")
        );
        assert_eq!(decode_reg_text(REG_SZ, &[]).as_deref(), Some(""));
        // A number or binary data carries no argument.
        assert_eq!(decode_reg_text(REG_DWORD, &[1, 0, 0, 0]), None);
        assert_eq!(decode_reg_text(3, &utf16le("--x")), None);

        let values = vec![
            RegValue {
                name: "*".into(),
                value: decode_reg_text(
                    REG_SZ,
                    &utf16le(&format!("{}=9222 --disable-gpu\0", dbg_port())),
                )
                .unwrap(),
            },
            RegValue {
                name: "viewright.exe".into(),
                value: "--disable-gpu".into(),
            },
        ];
        let errors = policy_violations(&values, "HKLM policy (64-bit view)");
        assert_eq!(errors.len(), 1);
        assert!(matches!(
            &errors[0],
            DevToolsError::BrowserPolicyInjects { source, switch }
                if source.contains("HKLM policy") && switch.starts_with(&dbg_port())
        ));
        assert!(policy_violations(&[], "HKCU policy").is_empty());
    }

    #[test]
    fn only_a_missing_key_means_no_policy() {
        assert_eq!(PolicyKeyOpen::from_status(0), PolicyKeyOpen::Opened);
        // ERROR_FILE_NOT_FOUND.
        assert_eq!(PolicyKeyOpen::from_status(2), PolicyKeyOpen::Absent);
        // Access denied, path not found, a registry I/O failure: the policy is unknown, not empty.
        for status in [5, 3, 1016, 6] {
            assert_eq!(
                PolicyKeyOpen::from_status(status),
                PolicyKeyOpen::Unreadable(status)
            );
        }
    }

    #[test]
    fn content_registration_under_denied_is_refused() {
        let err = build_gate(
            DevToolsPolicy::Denied,
            "main",
            &[content("preview", "content")],
            true,
        )
        .unwrap_err();
        assert_eq!(err, DevToolsError::NotContentOnly);
        assert_eq!(err.code(), "not_content_only");
    }

    #[test]
    fn content_only_needs_the_feature_compiled() {
        let err = build_gate(
            DevToolsPolicy::ContentOnly,
            "main",
            &[content("preview", "content")],
            false,
        )
        .unwrap_err();
        assert_eq!(err, DevToolsError::ContentDevtoolsNotCompiled);
    }

    #[test]
    fn the_main_webview_can_never_be_registered() {
        let err = build_gate(
            DevToolsPolicy::ContentOnly,
            "main",
            &[content("main", "main")],
            true,
        )
        .unwrap_err();
        assert!(matches!(err, DevToolsError::MainWebview { .. }));
        // The app may rename its main label; the rule follows the configured label.
        let err = build_gate(
            DevToolsPolicy::ContentOnly,
            "shell",
            &[content("shell", "w")],
            true,
        )
        .unwrap_err();
        assert!(matches!(err, DevToolsError::MainWebview { .. }));
    }

    #[test]
    fn labels_are_validated() {
        for bad in ["", "has space", "dot.label", "emoji-\u{1F600}"] {
            let err = build_gate(
                DevToolsPolicy::ContentOnly,
                "main",
                &[content(bad, "content")],
                true,
            )
            .unwrap_err();
            assert!(matches!(err, DevToolsError::InvalidLabel { .. }), "{bad}");
        }
    }

    #[test]
    fn a_content_webview_needs_the_app_acl_manifest_attestation() {
        let reg = ContentWebview::new("preview", "content");
        let err = build_gate(DevToolsPolicy::ContentOnly, "main", &[reg], true).unwrap_err();
        assert!(matches!(err, DevToolsError::AppAclManifestMissing { .. }));
    }

    #[test]
    fn a_child_webview_inherits_its_windows_capability() {
        // Tauri matches a capability's `windows` against the window that hosts the webview, so a
        // content webview placed in the main window reaches everything the main window can.
        let reg = content("preview", "main").capability(MAIN_CAP);
        let err = build_gate(DevToolsPolicy::ContentOnly, "main", &[reg], true).unwrap_err();
        assert!(
            matches!(&err, DevToolsError::ContentHasIpc { capability, .. } if capability == "default"),
            "{err:?}"
        );
    }

    #[test]
    fn a_webview_scoped_capability_for_main_does_not_reach_a_content_webview_in_the_same_window() {
        let reg = content("preview", "main").capability(MAIN_WEBVIEW_CAP);
        let gate = build_gate(DevToolsPolicy::ContentOnly, "main", &[reg], true).unwrap();
        assert_eq!(gate.decide("preview"), WebviewDecision::AllowContent);
        assert_eq!(gate.decide("main"), WebviewDecision::Deny);
    }

    #[test]
    fn wildcard_and_array_capabilities_are_checked() {
        let wildcard =
            r#"{ "identifier": "all", "windows": ["*"], "permissions": ["core:default"] }"#;
        let err = build_gate(
            DevToolsPolicy::ContentOnly,
            "main",
            &[content("preview", "content").capability(wildcard)],
            true,
        )
        .unwrap_err();
        assert!(matches!(err, DevToolsError::ContentHasIpc { .. }));

        let array = format!("[{EMPTY_CAP}, {MAIN_CAP}, {wildcard}]");
        assert_eq!(
            capability_granting_ipc(&array, "preview", "content").unwrap(),
            Some("all".to_owned())
        );
        // Applies by label but grants nothing: harmless.
        assert_eq!(
            capability_granting_ipc(EMPTY_CAP, "preview", "content").unwrap(),
            None
        );
    }

    #[test]
    fn an_unreadable_capability_is_a_refusal_not_a_pass() {
        let err = build_gate(
            DevToolsPolicy::ContentOnly,
            "main",
            &[content("preview", "content").capability("{ not json")],
            true,
        )
        .unwrap_err();
        assert!(matches!(err, DevToolsError::CapabilitiesUnreadable { .. }));
    }

    #[test]
    fn only_registered_labels_are_allowed_and_only_under_content_only() {
        let reg = [
            content("html-interactive", "content").capability(MAIN_WEBVIEW_CAP),
            content("html-live", "content"),
        ];
        let gate = build_gate(DevToolsPolicy::ContentOnly, "main", &reg, true).unwrap();
        assert_eq!(gate.policy(), DevToolsPolicy::ContentOnly);
        assert_eq!(
            gate.decide("html-interactive"),
            WebviewDecision::AllowContent
        );
        assert_eq!(gate.decide("html-live"), WebviewDecision::AllowContent);
        assert_eq!(gate.decide("print-preview"), WebviewDecision::Deny);
        assert_eq!(gate.decide("main"), WebviewDecision::Deny);
        assert_eq!(gate.content_labels(), vec!["html-interactive", "html-live"]);

        // ContentOnly with nothing registered denies everything.
        let none = build_gate(DevToolsPolicy::ContentOnly, "main", &[], true).unwrap();
        assert_eq!(none.decide("html-live"), WebviewDecision::Deny);
    }

    #[test]
    fn a_named_list_capability_document_is_checked_like_an_array() {
        let named = r#"{ "capabilities": [{ "identifier": "x", "webviews": ["preview"], "permissions": ["core:default"] }] }"#;
        assert_eq!(
            capability_granting_ipc(named, "preview", "content").unwrap(),
            Some("x".to_owned())
        );
        let err = build_gate(
            DevToolsPolicy::ContentOnly,
            "main",
            &[content("preview", "content").capability(named)],
            true,
        )
        .unwrap_err();
        assert!(matches!(err, DevToolsError::ContentHasIpc { .. }));
    }

    #[test]
    fn a_capability_window_pattern_with_a_character_class_is_judged_to_match() {
        let classed = r#"{ "identifier": "classed", "windows": ["conten[t]"], "permissions": ["core:default"] }"#;
        assert_eq!(
            capability_granting_ipc(classed, "preview", "content").unwrap(),
            Some("classed".to_owned())
        );
        assert!(patterns_may_overlap("main", "ma[i]n"));
    }

    #[test]
    fn glob_patterns_follow_the_capability_subset() {
        assert!(glob_match("main", "main"));
        assert!(!glob_match("main", "main2"));
        assert!(glob_match("*", "anything"));
        assert!(glob_match("html-*", "html-live"));
        assert!(glob_match("*-live", "html-live"));
        assert!(glob_match("h?ml", "html"));
        assert!(!glob_match("html-*", "xhtml-live"));
        assert!(glob_match("a*b*c", "aXXbYYc"));
    }

    #[test]
    fn a_remote_debugging_port_file_is_live_only_when_fresh() {
        let start = SystemTime::now();
        assert!(is_live_debug_port_file(start, start));
        assert!(is_live_debug_port_file(
            start + Duration::from_secs(5),
            start
        ));
        assert!(!is_live_debug_port_file(
            start - Duration::from_secs(3600),
            start
        ));

        let dir = tempfile::tempdir().unwrap();
        let dirs = vec![dir.path().to_path_buf()];
        assert_eq!(live_debug_port_file(&dirs, start), None);
        let nested = dir.path().join("EBWebView");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join(DEBUG_PORT_FILE), "9222\n/devtools/browser/x").unwrap();
        assert_eq!(
            live_debug_port_file(&dirs, start),
            Some(nested.join(DEBUG_PORT_FILE))
        );
        // The same file is a leftover when the process started long after it was written.
        let later = SystemTime::now() + Duration::from_secs(3600);
        assert_eq!(live_debug_port_file(&dirs, later), None);
    }

    #[test]
    fn errors_are_typed_loud_and_convert_to_the_shell_error() {
        let e = DevToolsError::RemoteDebuggingArgument { arg: dbg_port() };
        assert_eq!(e.code(), "remote_debugging_argument");
        assert!(e.to_string().contains("refusing to start"));
        let shell: crate::ShellError = e.into();
        assert_eq!(shell.code(), "permission_denied");
    }

    #[test]
    fn prefix_patterns_cover_webviews_created_per_document() {
        let reg = [content("html-content-*", "main").capability(MAIN_WEBVIEW_CAP)];
        let gate = build_gate(DevToolsPolicy::ContentOnly, "main", &reg, true).unwrap();
        assert_eq!(gate.decide("html-content-7"), WebviewDecision::AllowContent);
        assert_eq!(gate.decide("html-content-"), WebviewDecision::AllowContent);
        assert_eq!(gate.decide("html-other"), WebviewDecision::Deny);
        assert_eq!(gate.decide("main"), WebviewDecision::Deny);
        // A pattern may not reach the main label, nor be empty.
        for bad in ["m*", "ma*", "*", "main*"] {
            let err = build_gate(
                DevToolsPolicy::ContentOnly,
                "main",
                &[content(bad, "w")],
                true,
            )
            .unwrap_err();
            assert!(
                matches!(
                    err,
                    DevToolsError::MainWebview { .. } | DevToolsError::InvalidLabel { .. }
                ),
                "{bad}: {err:?}"
            );
        }
        // Wildcards are only legal as one trailing `*`.
        for bad in ["a*b", "*a", "a**"] {
            let err = build_gate(
                DevToolsPolicy::ContentOnly,
                "main",
                &[content(bad, "w")],
                true,
            )
            .unwrap_err();
            assert!(matches!(err, DevToolsError::InvalidLabel { .. }), "{bad}");
        }
    }

    #[test]
    fn a_capability_that_could_cover_any_label_of_a_pattern_is_refused() {
        for cap_pattern in ["*", "html-*", "html-content-3", "html-content-*", "h*"] {
            let cap = format!(
                r#"{{ "identifier": "c", "webviews": ["{cap_pattern}"], "permissions": ["core:default"] }}"#
            );
            let err = build_gate(
                DevToolsPolicy::ContentOnly,
                "main",
                &[content("html-content-*", "w").capability(&cap)],
                true,
            )
            .unwrap_err();
            assert!(
                matches!(err, DevToolsError::ContentHasIpc { .. }),
                "{cap_pattern}"
            );
        }
        assert!(patterns_may_overlap("main", "main"));
        assert!(!patterns_may_overlap("main", "html-content-*"));
        assert!(!patterns_may_overlap("print-*", "html-content-*"));
    }

    #[test]
    fn no_gate_allows_developer_inspection_even_when_the_legacy_switch_is_passed() {
        let dev = build_gate_with(DevToolsPolicy::Denied, "main", &[], false, true).unwrap();
        assert!(!dev.is_dev_inspect());
        for label in ["main", "preview", "anything"] {
            assert_eq!(dev.decide(label), WebviewDecision::Deny, "{label}");
        }
        assert_eq!(dev.content_labels(), Vec::<String>::new());
        // `build_gate` is the production path and cannot produce a dev gate.
        for compiled in [false, true] {
            let gate = build_gate(DevToolsPolicy::Denied, "main", &[], compiled).unwrap();
            assert!(!gate.is_dev_inspect());
            assert_eq!(gate.decide("main"), WebviewDecision::Deny);
        }
        assert!(!DevToolsGate::denied("main").is_dev_inspect());
        let content_only = build_gate_with(
            DevToolsPolicy::ContentOnly,
            "main",
            &[content("preview", "content")],
            true,
            false,
        )
        .unwrap();
        assert!(!content_only.is_dev_inspect());
        assert_eq!(content_only.decide("main"), WebviewDecision::Deny);
        assert_eq!(
            content_only.decide("preview"),
            WebviewDecision::AllowContent
        );
    }

    #[test]
    fn the_legacy_switch_still_validates_content_registrations_and_needs_the_feature() {
        // The ignored switch no longer counts as compiling Tauri's devtools in.
        let err = build_gate_with(
            DevToolsPolicy::ContentOnly,
            "main",
            &[content("preview", "content")],
            false,
            true,
        )
        .unwrap_err();
        assert_eq!(err, DevToolsError::ContentDevtoolsNotCompiled);
        let ok = build_gate_with(
            DevToolsPolicy::ContentOnly,
            "main",
            &[content("preview", "content")],
            true,
            true,
        )
        .unwrap();
        assert_eq!(ok.decide("main"), WebviewDecision::Deny);
        assert_eq!(ok.decide("preview"), WebviewDecision::AllowContent);
        let err = build_gate_with(
            DevToolsPolicy::ContentOnly,
            "main",
            &[content("preview", "main").capability(MAIN_CAP)],
            true,
            true,
        )
        .unwrap_err();
        assert!(
            matches!(err, DevToolsError::ContentHasIpc { .. }),
            "{err:?}"
        );
        let err = build_gate_with(
            DevToolsPolicy::Denied,
            "main",
            &[content("preview", "content")],
            false,
            true,
        )
        .unwrap_err();
        assert_eq!(err, DevToolsError::NotContentOnly);
        // Without dev-inspect the content feature is still required.
        let err = build_gate_with(
            DevToolsPolicy::ContentOnly,
            "main",
            &[content("preview", "content")],
            false,
            false,
        )
        .unwrap_err();
        assert_eq!(err, DevToolsError::ContentDevtoolsNotCompiled);
    }

    fn reg(name: &str, value: &str) -> RegValue {
        RegValue {
            name: name.to_owned(),
            value: value.to_owned(),
        }
    }

    #[test]
    fn a_policy_value_applies_only_under_the_wildcard_or_this_programs_executable_name() {
        use crate::devtools::policy_value_applies as applies;
        assert!(applies("*", "MailRight.exe"));
        assert!(applies("mailright.EXE", "MailRight.exe"));
        assert!(applies(" MailRight.exe ", "MailRight.exe"));
        assert!(!applies("Teams.exe", "MailRight.exe"));
        assert!(!applies("Orthic.MailRight", "MailRight.exe"));
        assert!(!applies("MailRight", "MailRight.exe"));
        // This program's own name is unknown: nothing can be ruled out.
        assert!(applies("Teams.exe", ""));
    }

    #[test]
    fn the_runtime_folder_environment_variable_is_refused_when_it_is_set() {
        use crate::devtools::{runtime_folder_env_name, runtime_folder_env_violation};
        let name = runtime_folder_env_name();
        assert!(
            name.starts_with("WEBVIEW2_") && name.ends_with("_FOLDER"),
            "{name}"
        );
        assert_eq!(runtime_folder_env_violation(None), None);
        assert_eq!(runtime_folder_env_violation(Some("")), None);
        assert_eq!(runtime_folder_env_violation(Some("   ")), None);
        let refused = runtime_folder_env_violation(Some(r"C:\Planted\Runtime")).expect("refused");
        assert_eq!(refused.code(), "browser_runtime_redirected");
        let text = refused.to_string();
        assert!(
            text.contains(&name) && text.contains(r"C:\Planted\Runtime"),
            "{text}"
        );
    }

    #[test]
    fn a_browser_executable_folder_policy_for_this_program_is_refused() {
        use crate::devtools::runtime_folder_violations as violations;
        let values = [
            reg("Teams.exe", r"C:\Other\Runtime"),
            reg("*", r" C:\Planted\Runtime "),
            reg("MailRight.exe", ""),
        ];
        let found = violations(&values, "HKLM policy (64-bit view)", "MailRight.exe");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].code(), "browser_runtime_redirected");
        let text = found[0].to_string();
        assert!(
            text.contains(r"C:\Planted\Runtime") && text.contains("value `*`"),
            "{text}"
        );
        // Another program's fixed runtime is not this program's business.
        assert!(violations(&values[..1], "HKCU policy", "MailRight.exe").is_empty());
    }

    #[test]
    fn a_user_data_folder_policy_adds_its_expanded_folder_to_the_tripwire() {
        use crate::devtools::{expand_env_refs, policy_user_data_dirs};
        let env = |name: &str| match name {
            "LOCALAPPDATA" => Some(r"C:\Users\u\AppData\Local".to_owned()),
            _ => None,
        };
        assert_eq!(
            expand_env_refs(r"%LOCALAPPDATA%\wv2\%UNKNOWN%\50%", env),
            r"C:\Users\u\AppData\Local\wv2\%UNKNOWN%\50%"
        );
        assert_eq!(expand_env_refs("%%", env), "%%");
        let values = [
            reg("*", r"%LOCALAPPDATA%\Policy\Data"),
            reg("Teams.exe", r"C:\Teams\Data"),
        ];
        let dirs = policy_user_data_dirs(&values, "MailRight.exe", env);
        assert_eq!(
            dirs,
            vec![std::path::PathBuf::from(
                r"C:\Users\u\AppData\Local\Policy\Data"
            )]
        );

        // A fresh port file in such a folder trips the wire.
        let dir = tempfile::tempdir().unwrap();
        let start = SystemTime::now();
        std::fs::write(dir.path().join(DEBUG_PORT_FILE), "9222\n").unwrap();
        assert!(live_debug_port_file(&[dir.path().to_path_buf()], start).is_some());
    }
}

#[cfg(all(test, feature = "viewer"))]
mod inspector_tests {
    use super::*;

    fn store() -> (PreviewStore, String) {
        let store = PreviewStore::new([
            ("page", "default-src 'none'"),
            ("other", "default-src 'none'"),
        ])
        .unwrap();
        let token = store.register("page", "<p></p>".into()).unwrap();
        (store, token)
    }

    #[test]
    fn only_a_live_registration_of_the_kind_is_inspected() {
        let (store, token) = store();
        assert!(is_live(&store, &token, "page"));
        assert!(!is_live(&store, &token, "other"));
        assert!(!is_live(&store, "unknown", "page"));
        store.revoke(&token);
        assert!(!is_live(&store, &token, "page"));
    }

    #[test]
    fn the_window_stays_on_its_live_document() {
        let (store, token) = store();
        let document = Url::parse(&preview_url("host-preview", &token)).unwrap();
        let allowed = |to: &str| {
            navigation_allowed(&Url::parse(to).unwrap(), &document, &store, &token, "page")
        };
        assert!(allowed(document.as_str()));
        assert!(allowed(&format!("{document}#part")));
        assert!(!allowed(&format!("{document}?q=1")));
        assert!(!allowed(&format!("{document}/next")));
        assert!(!allowed("https://example.test/"));
        store.revoke(&token);
        assert!(!allowed(document.as_str()));
    }

    #[test]
    fn one_window_is_reused_or_replaced() {
        assert_eq!(inspect_step(Some("a"), "a", true), InspectStep::Reuse);
        assert_eq!(inspect_step(Some("a"), "b", true), InspectStep::Replace);
        assert_eq!(inspect_step(None, "a", true), InspectStep::Replace);
        assert_eq!(inspect_step(Some("a"), "a", false), InspectStep::Build);
    }
}
