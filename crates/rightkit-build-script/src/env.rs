//! The environment reads a build script needs, so an app that bans `std::env::var` in its own
//! code has one owner for them.

use std::path::PathBuf;

/// `CARGO_CFG_TARGET_OS`.
#[must_use]
pub fn target_os() -> Option<String> {
    std::env::var("CARGO_CFG_TARGET_OS").ok()
}

/// True for Windows and macOS, the desktop systems the apps ship on.
#[must_use]
pub fn is_desktop_target() -> bool {
    matches!(target_os().as_deref(), Some("windows" | "macos"))
}

/// True when the package's feature `name` is on (`CARGO_FEATURE_<NAME>`).
#[must_use]
pub fn feature(name: &str) -> bool {
    std::env::var_os(feature_var(name)).is_some()
}

fn feature_var(name: &str) -> String {
    format!(
        "CARGO_FEATURE_{}",
        name.replace('-', "_").to_ascii_uppercase()
    )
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

#[cfg(test)]
mod tests {
    #[test]
    fn a_feature_variable_is_spelled_as_cargo_spells_it() {
        assert_eq!(
            super::feature_var("tauri-shell"),
            "CARGO_FEATURE_TAURI_SHELL"
        );
    }
}
