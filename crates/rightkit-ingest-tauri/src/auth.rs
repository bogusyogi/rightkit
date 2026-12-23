//! Auth-related filesystem paths — profile directories and cookie exports.
//!
//! Separated from `browser.rs` so URL-parsing logic and HTTP concerns in that
//! module don't mix with path-resolution concerns here.

use std::path::PathBuf;

/// Root directory under which per-platform auth profiles and auth-related
/// files (cookie exports, raw pasted cookie input, profile cookie header)
/// live.  Follows the pinned app-data root.
pub fn auth_root() -> PathBuf {
    crate::contract::app_data_root().join("auth")
}

/// Persistent browser-profile directory for a named auth platform
/// (e.g. `"instagram"`, `"threads"`).  Follows the pinned app-data root.
///
/// `platform` must be a single non-empty segment: no empty value, no path
/// separators, and no parent-directory references. This prevents callers
/// from using the helper to escape `auth/` by passing `".."`.
pub fn auth_profile_dir(platform: &str) -> Result<PathBuf, String> {
    validate_auth_platform_segment(platform)?;
    Ok(crate::contract::app_data_root().join("auth").join(platform))
}

/// Returns an error if `platform` is not safe to append under `auth/` as a
/// single path segment.
pub(crate) fn validate_auth_platform_segment(platform: &str) -> Result<(), String> {
    if platform.is_empty() {
        return Err("auth platform segment must be non-empty".to_string());
    }
    if platform == "." || platform == ".." {
        return Err(format!("auth platform segment {platform:?} is not allowed"));
    }
    if platform.contains('/') || platform.contains('\\') {
        return Err(format!(
            "auth platform segment must not contain path separators: {platform:?}"
        ));
    }
    if platform.contains("..") {
        return Err(format!(
            "auth platform segment must not contain parent-directory references: {platform:?}"
        ));
    }
    Ok(())
}

/// Path where exported Instagram cookies (Netscape format) are written.
pub fn exported_cookies_path() -> PathBuf {
    auth_root().join("instagram_cookies.txt")
}

/// Path for the exported Instagram profile cookie header. Kept as a helper
/// because multiple call sites share it.
pub fn instagram_profile_cookie_header_path() -> PathBuf {
    auth_root().join("instagram_profile_cookie_header.txt")
}
