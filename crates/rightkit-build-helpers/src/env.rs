//! The environment reads a build script needs, so an app that bans `std::env::var` in its own
//! code has one owner for them.

use std::path::PathBuf;

/// `CARGO_CFG_TARGET_OS`.
#[must_use]
pub fn target_os() -> Option<String> {
    std::env::var("CARGO_CFG_TARGET_OS").ok()
}

/// `CARGO_CFG_TARGET_ARCH`.
#[must_use]
pub fn target_arch() -> Option<String> {
    std::env::var("CARGO_CFG_TARGET_ARCH").ok()
}

/// `CARGO_MANIFEST_DIR`.
pub fn manifest_dir() -> Result<PathBuf, String> {
    std::env::var("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .map_err(|error| format!("CARGO_MANIFEST_DIR: {error}"))
}

/// `OUT_DIR`.
pub fn out_dir() -> Result<PathBuf, String> {
    std::env::var("OUT_DIR")
        .map(PathBuf::from)
        .map_err(|error| format!("OUT_DIR: {error}"))
}

/// `TAURI_CONFIG`, when it is set and is UTF-8.
#[must_use]
pub fn tauri_config() -> Option<String> {
    std::env::var("TAURI_CONFIG").ok()
}

/// Whether `TAURI_CONFIG` is set at all.
#[must_use]
pub fn tauri_config_is_set() -> bool {
    std::env::var_os("TAURI_CONFIG").is_some()
}

/// Sets `TAURI_CONFIG` for the rest of this build script.
pub fn set_tauri_config(patch: &str) {
    std::env::set_var("TAURI_CONFIG", patch);
}

/// `SWIFT_EXEC`, or `swift`.
#[must_use]
pub fn swift_exec() -> String {
    std::env::var("SWIFT_EXEC").unwrap_or_else(|_| "swift".into())
}
