//! WebView2 profile environment: the user-data folder and extra browser arguments an app gives its WebView2 engine
//! (Orthic-Labs/rightkit#386).
//!
//! WebView2 reads `WEBVIEW2_USER_DATA_FOLDER`, `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` and
//! `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` from the process environment, and they win over the API parameters the app
//! passes. So [`apply`] must run during startup, before any window exists; a later call changes nothing for an
//! environment that already exists. Everything here is pure except [`apply`], which sets the variables for this
//! process only. On Windows it first scrubs an inherited value of those loader variables that the profile does not
//! set (an inherited browser-arguments value could open a remote-debugging port, an inherited executable folder
//! could load another browser), in every build; no Cargo feature keeps inherited values. A profile that calls
//! [`ProfileEnv::keep_existing_user_data_folder`] keeps a launcher-chosen user data folder.
//!
//! [`ProfileEnv`] is a validated, typed view of the variables. Arguments are validated because WebView2 splits them
//! on spaces: an argument with whitespace, a control character or no leading `--` is refused, and so is any argument
//! that opens a debugging port, turns off the sandbox or lifts web security. Those are shell policy, not app choice.

use std::path::{Component, Path, PathBuf};
#[cfg(any(windows, test))]
use std::time::{Duration, Instant};

#[cfg(windows)]
use rightkit_child_process::file_holders::end_holders_of;

use crate::ShellError;

/// Environment variable WebView2 reads for its user-data folder.
pub const ENV_USER_DATA_FOLDER: &str = "WEBVIEW2_USER_DATA_FOLDER";
/// Environment variable WebView2 reads for extra Chromium arguments (space separated). Put together
/// at run time, as the names in `devtools.rs` are: `right-release` refuses a binary that spells it.
pub fn env_additional_browser_arguments() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| crate::devtools::unrev("STNEMUGRA_RESWORB_LANOITIDDA_2WEIVBEW"))
}
/// Environment variable WebView2 reads for the folder that holds the browser it loads.
pub const ENV_BROWSER_EXECUTABLE_FOLDER: &str = "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER";
/// Environment variable WebView2 reads for the first-paint background, `AARRGGBB` hex.
pub const ENV_DEFAULT_BACKGROUND_COLOR: &str = "WEBVIEW2_DEFAULT_BACKGROUND_COLOR";
/// The loader variables an inherited value of which the shell removes on Windows before it applies
/// the profile.
fn loader_variables() -> [&'static str; 3] {
    [
        ENV_USER_DATA_FOLDER,
        env_additional_browser_arguments(),
        ENV_BROWSER_EXECUTABLE_FOLDER,
    ]
}
/// Most extra arguments one profile may carry.
pub const MAX_ARGUMENTS: usize = 16;
/// Longest accepted extra argument, in bytes.
pub const MAX_ARGUMENT_BYTES: usize = 256;

/// Argument prefixes the shell refuses (matched case-insensitively, after the leading `--`).
const REFUSED_ARGUMENT_PREFIXES: [&str; 5] = [
    "--remote-debugging",
    "--remote-allow-origins",
    "--no-sandbox",
    "--disable-web-security",
    "--allow-file-access-from-files",
];

/// The WebView2 profile an app asks for. Build it with [`ProfileEnv::new`] and the setters, then
/// hand it to [`apply`] before the first webview is created.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProfileEnv {
    /// Absolute folder that holds the WebView2 profile. `None` leaves WebView2's default.
    pub user_data_folder: Option<PathBuf>,
    /// Extra Chromium arguments, each starting with `--`.
    pub additional_browser_args: Vec<String>,
    /// First-paint background `[r, g, b, a]`. `None` leaves WebView2's default (white).
    pub background_color: Option<[u8; 4]>,
    /// Keep a user data folder that is already set in the environment (a QA launcher chose it)
    /// instead of replacing it with this profile's folder.
    pub keep_existing_user_data_folder: bool,
}

impl ProfileEnv {
    /// An empty profile: WebView2 defaults, no extra arguments.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the user-data folder (must be absolute; checked by [`plan`]).
    pub fn user_data_folder(mut self, folder: impl Into<PathBuf>) -> Self {
        self.user_data_folder = Some(folder.into());
        self
    }

    /// Add one extra browser argument (checked by [`plan`]).
    pub fn arg(mut self, argument: impl Into<String>) -> Self {
        self.additional_browser_args.push(argument.into());
        self
    }

    /// Paint the first frame in `color` (`[r, g, b, a]`), so a hidden window does not paint white
    /// before the page loads. `None` keeps WebView2's default.
    pub fn default_background_color(mut self, color: Option<[u8; 4]>) -> Self {
        self.background_color = color;
        self
    }

    /// Keep a user data folder already set in the environment instead of this profile's folder.
    pub fn keep_existing_user_data_folder(mut self, keep: bool) -> Self {
        self.keep_existing_user_data_folder = keep;
        self
    }
}

/// The `(variable, value)` pairs [`apply`] would set, after validation. Pure: nothing is set.
pub fn plan(env: &ProfileEnv) -> Result<Vec<(&'static str, String)>, ShellError> {
    let mut out = Vec::new();
    if let Some(folder) = &env.user_data_folder {
        out.push((
            ENV_USER_DATA_FOLDER,
            checked_folder(folder)?.to_string_lossy().into_owned(),
        ));
    }
    if !env.additional_browser_args.is_empty() {
        out.push((
            env_additional_browser_arguments(),
            checked_arguments(&env.additional_browser_args)?,
        ));
    }
    if let Some([r, g, b, a]) = env.background_color {
        out.push((
            ENV_DEFAULT_BACKGROUND_COLOR,
            format!("{a:02X}{r:02X}{g:02X}{b:02X}"),
        ));
    }
    Ok(out)
}

/// Validate `env`, create its user data folder, then set the WebView2 variables for this process.
/// Call during startup, before any thread reads the environment (the variables are process-wide).
/// Validation runs for the whole profile before anything is set or created. On Windows an inherited
/// loader variable the profile does not set is removed (see the module documentation), also when this
/// returns an error.
pub fn apply(env: &ProfileEnv) -> Result<(), ShellError> {
    let inherited_folder = std::env::var_os(ENV_USER_DATA_FOLDER).filter(|v| !v.is_empty());
    let keep_folder = env.keep_existing_user_data_folder && inherited_folder.is_some();
    // First, so an app that carries on after an error below still opens no webview with an
    // inherited debugging port or browser choice.
    if cfg!(windows) {
        for name in loader_variables() {
            if !(keep_folder && name == ENV_USER_DATA_FOLDER) {
                std::env::remove_var(name);
            }
        }
    }
    let mut entries = plan(env)?;
    if keep_folder {
        entries.retain(|(name, _)| *name != ENV_USER_DATA_FOLDER);
    }
    if let Some(folder) = &env.user_data_folder {
        if !keep_folder {
            std::fs::create_dir_all(folder).map_err(|e| {
                ShellError::Io(format!("create user data folder {}: {e}", folder.display()))
            })?;
        }
    }
    for (name, value) in entries {
        std::env::set_var(name, value);
    }
    Ok(())
}

/// WebView2 draws a focused control's tooltip as a window of its own, which shows even when the app's
/// window does not. A session nobody watches turns that off. Call it before the first webview.
#[cfg(windows)]
pub(crate) fn mute_tooltips() {
    let name = env_additional_browser_arguments();
    let set = std::env::var(name).unwrap_or_default();
    std::env::set_var(name, without_tooltips(&set));
}

/// `arguments` with the tooltip feature off. The last `--disable-features` counts, and the one wry
/// passes comes earlier, so its features are repeated.
#[cfg(any(windows, test))]
fn without_tooltips(arguments: &str) -> String {
    const LIST: &str = "--disable-features=";
    const TOOLTIP: &str = "KeyboardAccessibleTooltip";
    if arguments.contains(TOOLTIP) {
        return arguments.to_owned();
    }
    let mut all: Vec<String> = arguments.split_whitespace().map(str::to_owned).collect();
    match all.iter_mut().rev().find(|a| a.starts_with(LIST)) {
        Some(list) => list.push_str(&format!(",{TOOLTIP}")),
        None => all.push(format!(
            "{LIST}msWebOOUI,msPdfOOUI,msSmartScreenProtection,{TOOLTIP}"
        )),
    }
    all.join(" ")
}

fn checked_folder(folder: &Path) -> Result<&Path, ShellError> {
    let text = folder.to_string_lossy();
    if text.trim().is_empty() || text.contains('\0') {
        return Err(ShellError::Invalid("user data folder is empty".into()));
    }
    if !folder.is_absolute() {
        return Err(ShellError::Invalid(
            "user data folder must be an absolute path".into(),
        ));
    }
    if folder
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(ShellError::Invalid(
            "user data folder must not contain '..'".into(),
        ));
    }
    Ok(folder)
}

fn checked_arguments(arguments: &[String]) -> Result<String, ShellError> {
    if arguments.len() > MAX_ARGUMENTS {
        return Err(ShellError::Invalid(format!(
            "at most {MAX_ARGUMENTS} browser arguments"
        )));
    }
    for argument in arguments {
        check_argument(argument)?;
    }
    Ok(arguments.join(" "))
}

fn check_argument(argument: &str) -> Result<(), ShellError> {
    let refuse = |why: &str| ShellError::Invalid(format!("browser argument refused: {why}"));
    if argument.len() > MAX_ARGUMENT_BYTES {
        return Err(refuse("too long"));
    }
    if !argument.starts_with("--") || argument.len() == 2 {
        return Err(refuse("must start with a double dash"));
    }
    if argument
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '"')
    {
        return Err(refuse(
            "contains whitespace, a control character or a quote",
        ));
    }
    let lower = argument.to_ascii_lowercase();
    if REFUSED_ARGUMENT_PREFIXES
        .iter()
        .any(|p| lower.starts_with(p))
    {
        return Err(refuse("not allowed by shell policy"));
    }
    Ok(())
}

/// How long a start waits for the WebView2 processes of the app's last run to end.
#[cfg(windows)]
const PROFILE_RELEASE_LIMIT: Duration = Duration::from_secs(10);

/// Waits until no WebView2 process holds this app's profile: the folder in [`ENV_USER_DATA_FOLDER`], or else
/// `default_folder`. One that stays is left over from the last run, as the caller is the only instance: it is ended.
#[cfg(windows)]
pub(crate) fn wait_for_released_profile(default_folder: &Path) {
    let folder = std::env::var_os(ENV_USER_DATA_FOLDER)
        .filter(|folder| !folder.is_empty())
        .map_or_else(|| default_folder.to_path_buf(), PathBuf::from);
    let lock = folder.join("EBWebView").join("lockfile");
    if !released_within(PROFILE_RELEASE_LIMIT, || profile_lock_is_held(&lock)) {
        let limit = Duration::from_secs(5);
        let ended = end_holders_of(&lock, "msedgewebview2.exe", limit);
        let free = released_within(limit, || profile_lock_is_held(&lock));
        eprintln!("webview2: the last run still held the profile; ended {ended:?}, free: {free}");
    }
}

/// WebView2 opens this file for itself alone and Windows deletes it when its last process ends.
#[cfg(windows)]
fn profile_lock_is_held(lock: &Path) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5; // the file is being deleted
    const ERROR_SHARING_VIOLATION: i32 = 32;
    match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock)
    {
        Ok(_) => false,
        Err(error) => matches!(
            error.raw_os_error(),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
        ),
    }
}

#[cfg(any(windows, test))]
fn released_within(limit: Duration, mut held: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while held() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

#[cfg(test)]
#[path = "../tests/private/webview2_env.rs"]
mod tests;
