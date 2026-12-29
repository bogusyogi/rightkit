//! Stable roots for the context runtime, resolved by `rightkit_fs::AppDirs`.
//!
//! The installed state root predates the host app and does not move, so existing
//! installed data carries over. `RIGHTKIT_CONTEXT_STATE_ROOT` and `RIGHTKIT_CONTEXT_CACHE_ROOT`
//! pin a scratch tree for tests and operators.

use std::path::PathBuf;
use std::sync::OnceLock;

use rightkit_fs::app_dirs::{AppDirs, AppId, Options};

/// Name of the product as it appears under the user's data tree. The host app sets
/// `RIGHTKIT_CONTEXT_PRODUCT_DIR` when it builds (cargo `[env]`), so every binary of one build
/// agrees and no entry point can forget to install it. Changing it moves the installed data.
pub const PRODUCT_DIR_NAME: &str = match option_env!("RIGHTKIT_CONTEXT_PRODUCT_DIR") {
    Some(name) => name,
    None => "rightkit-context",
};

/// Folder under the suite's `shared/tools` that holds versioned copies of the engine binaries. The
/// host sets `RIGHTKIT_CONTEXT_SHARED_RUNTIME_DIR` when it builds; unset, no shared copy is trusted.
pub const SHARED_RUNTIME_DIR: Option<&str> = option_env!("RIGHTKIT_CONTEXT_SHARED_RUNTIME_DIR");

/// File name of the host binary that marks a Linux install directory. The host sets
/// `RIGHTKIT_CONTEXT_ENGINE_BINARY` when it builds; unset, no directory is recognised by it.
pub const ENGINE_BINARY: Option<&str> = option_env!("RIGHTKIT_CONTEXT_ENGINE_BINARY");

/// Name of the environment variable that carries the caller's push session. A host with its own
/// name sets `RIGHTKIT_CONTEXT_PUSH_SESSION_ENV` when it builds.
pub const PUSH_SESSION_ENV: &str = match option_env!("RIGHTKIT_CONTEXT_PUSH_SESSION_ENV") {
    Some(name) => name,
    None => "RIGHTKIT_CONTEXT_PUSH_SESSION",
};

/// Prefix of the environment variables a caller sets on a running host. A host with its own names
/// sets `RIGHTKIT_CONTEXT_ENV_PREFIX` when it builds.
pub const ENV_PREFIX: &str = match option_env!("RIGHTKIT_CONTEXT_ENV_PREFIX") {
    Some(prefix) => prefix,
    None => "RIGHTKIT_CONTEXT",
};

/// Crate or binary name of the host recorded as the writer of a stored vector
/// (`RIGHTKIT_CONTEXT_HOST_COMPONENT`).
pub const HOST_COMPONENT: &str = match option_env!("RIGHTKIT_CONTEXT_HOST_COMPONENT") {
    Some(name) => name,
    None => "rightkit-context-runtime",
};

/// What a user types before a subcommand named in a hint, with its trailing space
/// (`RIGHTKIT_CONTEXT_HOST_COMMAND`).
pub const HOST_COMMAND: &str = match option_env!("RIGHTKIT_CONTEXT_HOST_COMMAND") {
    Some(command) => command,
    None => "",
};

/// The host's build version, recorded in build information, stored provenance, the resident
/// endpoint and a compile-control qualification (`RIGHTKIT_CONTEXT_HOST_BUILD`).
pub const HOST_BUILD: &str = match option_env!("RIGHTKIT_CONTEXT_HOST_BUILD") {
    Some(build) => build,
    None => "0.4.0",
};

/// Result shown for the check tiers the resident sensors do not run
/// (`RIGHTKIT_CONTEXT_ROUTED_CHECK_LABEL`).
pub const ROUTED_CHECK_LABEL: &str = match option_env!("RIGHTKIT_CONTEXT_ROUTED_CHECK_LABEL") {
    Some(label) => label,
    None => "routed to the project checker",
};

/// The host app's name as it appears in text shown to the user (`RIGHTKIT_CONTEXT_HOST_NAME`).
pub const HOST_NAME: &str = match option_env!("RIGHTKIT_CONTEXT_HOST_NAME") {
    Some(name) => name,
    None => "the app",
};

/// Name this runtime takes a model lease under (`RIGHTKIT_CONTEXT_MODEL_LEASE_NAME`).
pub const MODEL_LEASE_NAME: &str = match option_env!("RIGHTKIT_CONTEXT_MODEL_LEASE_NAME") {
    Some(name) => name,
    None => "rightkit-context",
};

/// App name recorded in the shared model store (`RIGHTKIT_CONTEXT_MODEL_STORE_APP`). Changing it
/// moves the installed model registration.
pub const MODEL_STORE_APP: &str = match option_env!("RIGHTKIT_CONTEXT_MODEL_STORE_APP") {
    Some(name) => name,
    None => "rightkit-context",
};

/// Apps whose session-transcript rows this build accepts, comma separated
/// (`RIGHTKIT_CONTEXT_TRANSCRIPT_HOSTS`). Unset, no transcript row is accepted.
pub const TRANSCRIPT_HOSTS: &str = match option_env!("RIGHTKIT_CONTEXT_TRANSCRIPT_HOSTS") {
    Some(hosts) => hosts,
    None => "",
};

pub fn transcript_hosts() -> Vec<&'static str> {
    TRANSCRIPT_HOSTS
        .split(',')
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .collect()
}

pub fn host_env_name(suffix: &str) -> String {
    format!("{ENV_PREFIX}_{suffix}")
}

pub fn host_env(suffix: &str) -> Result<String, std::env::VarError> {
    std::env::var(host_env_name(suffix))
}

pub const SKILL_LIBRARY_KIND: &str = "skill-library";

static RESIDENT_WORKSPACE: OnceLock<PathBuf> = OnceLock::new();

pub fn set_resident_workspace(root: PathBuf) {
    RESIDENT_WORKSPACE.get_or_init(|| root);
}

pub fn resident_workspace() -> Option<PathBuf> {
    RESIDENT_WORKSPACE.get().cloned()
}

pub fn skill_library_root() -> Option<PathBuf> {
    let dirs = resolve(AppId::new(
        PRODUCT_DIR_NAME,
        Some(rightkit_roots::SUITE_DIR_NAME),
    ))?;
    let vendor = dirs.local.parent()?.to_path_buf();
    Some(
        vendor
            .join("shared")
            .join("tools")
            .join(SKILL_LIBRARY_KIND)
            .join("current"),
    )
}

pub fn remove_file_reporting(path: &std::path::Path, what: &str) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => crate::lifecycle_log::emit(serde_json::json!({
            "event": format!("{}_file_not_removed", PRODUCT_DIR_NAME.to_ascii_lowercase()),
            "what": what,
            "path": path,
            "error": error.to_string(),
        })),
    }
}

/// Resolve the product folders from the process environment: release namespace, never the
/// development one.
fn resolve(app: AppId) -> Option<AppDirs> {
    let options = Options::current().dev(false);
    AppDirs::resolve_with(&app, &options, &|key| std::env::var_os(key)).ok()
}

fn override_dir(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value.filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// Stable cache root: regenerable caches, `AppDirs::cache`: `~/Library/Caches/<product>` on the
/// Mac, `%LOCALAPPDATA%\<product>\Cache` on Windows (never the state folder).
pub fn cache_root() -> PathBuf {
    if let Some(dir) = override_dir(crate::qa_env::cache_root()) {
        return dir;
    }
    resolve(AppId::new(PRODUCT_DIR_NAME, None))
        .map(|dirs| dirs.cache)
        .unwrap_or_else(|| PathBuf::from(PRODUCT_DIR_NAME))
}

/// Installed state root: `<data base>/<suite>/<product>/state`, with
/// `%LOCALAPPDATA%` as the Windows base and `~/Library/Application Support` as
/// the Mac base. Holds the databases, `run/`, `resident.json` and `models/`.
pub fn state_root() -> PathBuf {
    if let Some(dir) = override_dir(crate::qa_env::state_root()) {
        return dir;
    }
    resolve(AppId::new(
        PRODUCT_DIR_NAME,
        Some(rightkit_roots::SUITE_DIR_NAME),
    ))
    .map(|dirs| dirs.local)
    .unwrap_or_else(|| PathBuf::from(PRODUCT_DIR_NAME))
    .join("state")
}

pub fn install_blueprint_state_root() {
    rightkit_repo_graph::graph_dir::set_state_root(state_root());
}

/// `state/resident.json`: `{pid, endpoint, generation, started, ts}`.
pub fn resident_json_path() -> PathBuf {
    state_root().join("resident.json")
}
