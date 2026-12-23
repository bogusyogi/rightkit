//! OS-visible auth helpers for cookie import/export and sign-in browser launch.
//!
//! The browser mechanics shared with the auth flow live in `browser.rs`.

use std::path::Path;

/// Open a HEADED browser at the platform login so the user can sign in once.
/// Returns the browser child process so the caller can watch for its exit.
pub fn open_signin(
    login_url: &str,
    profile_dir: &Path,
) -> Result<rightkit_child_process::OwnedChild, String> {
    crate::browser::open_profile_browser(login_url, profile_dir)
}
