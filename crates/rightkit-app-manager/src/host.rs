//! What the host app tells this crate about itself: its identity (so it never lists, quits or
//! uninstalls itself), its state folder and whether its privileged helper is approved.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// The host app's identity, matched case-insensitively by prefix.
#[derive(Clone, Debug, Default)]
pub struct HostIdentity {
    /// Bundle id prefix, for example `com.example.myapp`.
    pub bundle_id_prefix: String,
    /// App or process name prefix, for example `MyApp`.
    pub name_prefix: String,
    /// The name shown in refusals, for example `MyApp`.
    pub display_name: String,
}

static IDENTITY: OnceLock<HostIdentity> = OnceLock::new();
static STATE_DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
static STATE_DIRECTORY_RESOLVER: OnceLock<Box<dyn Fn() -> Option<PathBuf> + Send + Sync>> =
    OnceLock::new();
static HELPER_ENABLED: AtomicBool = AtomicBool::new(false);
static HELPER_PROBE: OnceLock<Box<dyn Fn() -> bool + Send + Sync>> = OnceLock::new();
static HOME_RESOLVER: OnceLock<Box<dyn Fn() -> PathBuf + Send + Sync>> = OnceLock::new();

/// Set the host app's identity. Only the first call takes effect; returns `false` otherwise.
pub fn set_host_identity(identity: HostIdentity) -> bool {
    IDENTITY.set(identity).is_ok()
}

/// Name the host app's state folder (inventory, icon and update caches). Only the first call takes
/// effect; returns `false` otherwise.
pub fn set_state_directory(dir: PathBuf) -> bool {
    STATE_DIRECTORY.set(dir).is_ok()
}

/// Have the host app resolve its state folder on every lookup, for a host whose folder cannot be known
/// at startup (an account home that is unavailable then): a folder set once would lose the inventory,
/// icon and update caches for the rest of the run, where a resolver is asked again each time and `None`
/// means "not available yet". When set it takes the place of [`set_state_directory`]. Only the first
/// call takes effect; returns `false` otherwise.
pub fn set_state_directory_resolver(
    resolver: impl Fn() -> Option<PathBuf> + Send + Sync + 'static,
) -> bool {
    STATE_DIRECTORY_RESOLVER.set(Box::new(resolver)).is_ok()
}

/// Report whether the host app's privileged helper is approved (default `false`).
pub fn set_privileged_helper_enabled(enabled: bool) {
    HELPER_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Have the host app answer whether its privileged helper is approved, asked afresh on every check
/// (for a host whose helper state changes while the process runs, for example one read from a state
/// file another process writes). When set it replaces the flag of [`set_privileged_helper_enabled`].
/// Only the first call takes effect; returns `false` otherwise.
pub fn set_privileged_helper_probe(probe: impl Fn() -> bool + Send + Sync + 'static) -> bool {
    HELPER_PROBE.set(Box::new(probe)).is_ok()
}

/// [`set_privileged_helper_probe`] over the state the host app's UI publishes: the helper is approved only
/// while the object's `helper` field is `"enabled"`.
pub fn set_privileged_helper_published_state(
    published: impl Fn() -> Option<serde_json::Value> + Send + Sync + 'static,
) -> bool {
    set_privileged_helper_probe(move || helper_published_enabled(published()))
}

fn helper_published_enabled(state: Option<serde_json::Value>) -> bool {
    state.is_some_and(|state| state["helper"] == "enabled")
}

#[cfg(unix)]
pub(crate) fn state_directory() -> Option<PathBuf> {
    match STATE_DIRECTORY_RESOLVER.get() {
        Some(resolve) => resolve(),
        None => STATE_DIRECTORY.get().cloned(),
    }
}

#[cfg(unix)]
pub(crate) fn privileged_helper_enabled() -> bool {
    match HELPER_PROBE.get() {
        Some(probe) => probe(),
        None => HELPER_ENABLED.load(Ordering::Relaxed),
    }
}

#[cfg(unix)]
pub(crate) fn display_name() -> String {
    IDENTITY
        .get()
        .map(|id| id.display_name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "This app".to_owned())
}

/// The host app's name for the middle of a sentence: its display name as given, else `this app`.
#[cfg(unix)]
pub(crate) fn display_name_inline() -> String {
    IDENTITY
        .get()
        .map(|id| id.display_name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "this app".to_owned())
}

#[cfg(unix)]
fn prefix_match(text: &str, prefix: &str) -> bool {
    !prefix.is_empty() && text.to_lowercase().starts_with(&prefix.to_lowercase())
}

#[cfg(unix)]
pub(crate) fn is_host_bundle_id(bundle_id: &str) -> bool {
    IDENTITY
        .get()
        .is_some_and(|id| prefix_match(bundle_id, &id.bundle_id_prefix))
}

#[cfg(unix)]
pub(crate) fn is_host_name(name: &str) -> bool {
    IDENTITY
        .get()
        .is_some_and(|id| prefix_match(name, &id.name_prefix))
}

/// Resolve the account's home folder with the host's own rule (for example, a host whose shells run with a
/// `HOME` inside a per-profile folder and must scan the real account's `~/Applications` and `~/Library`).
/// Called on every lookup on macOS and Linux (the Windows inventory does not read a home folder). Once set, it
/// replaces the default (`HOME`, falling back to the password database when that is `/`). The first call wins;
/// it returns false if a resolver was already set.
pub fn set_account_home_resolver(resolver: impl Fn() -> PathBuf + Send + Sync + 'static) -> bool {
    HOME_RESOLVER.set(Box::new(resolver)).is_ok()
}

#[cfg(unix)]
/// The account's home folder: `HOME` (`USERPROFILE` on Windows); on Unix the password database's
/// home when `HOME` is unset or `/`.
pub(crate) fn account_home() -> PathBuf {
    if let Some(resolve) = HOME_RESOLVER.get() {
        return resolve();
    }
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let env = std::env::var_os(variable)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    #[cfg(unix)]
    if env == std::path::Path::new("/")
        && let Some(dir) = passwd_home()
    {
        return dir;
    }
    env
}

#[cfg(unix)]
fn passwd_home() -> Option<PathBuf> {
    let mut buffer = vec![0 as libc::c_char; 16_384];
    // SAFETY: an all-zero `passwd` is a valid out-parameter for `getpwuid_r`.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: the buffer outlives the call and `found` points into `entry` or is null.
    let status = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if status != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    // SAFETY: `pw_dir` is a NUL-terminated string inside `buffer`.
    let dir = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
    use std::os::unix::ffi::OsStrExt;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes())))
}

#[cfg(test)]
mod published_helper_tests {
    use super::helper_published_enabled;
    use serde_json::json;

    #[test]
    fn only_a_published_enabled_helper_counts() {
        assert!(helper_published_enabled(Some(json!({"helper": "enabled"}))));
        assert!(!helper_published_enabled(Some(
            json!({"helper": "requiresApproval"})
        )));
        assert!(!helper_published_enabled(Some(json!({}))));
        assert!(!helper_published_enabled(None));
    }
}
