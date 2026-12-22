//! The start-up steps every app runs before its database and first webview, in one fixed order:
//! the DevTools process-start guard, the WebView2 profile, the app's own pre-claim step and the
//! app's instance claim.
//!
//! The app passes its own claim call, so its service name and failure policy do not change. Run a
//! private worker before [`begin`].
//!
//! [`begin`] does not read launch arguments. The shell plugin delivers the first launch's
//! arguments, so an app using the plugin must not also call
//! [`open_url::capture_launch_args`](crate::open_url::capture_launch_args).
//!
//! The plugin also makes its own instance claim by default. An app that claims through [`begin`]
//! must set `.single_instance(false)` on the shell builder in every build. Otherwise the second
//! claim can find this process's own claim and exit the app. `claim_instance: false` does not turn
//! the plugin's claim off.

use crate::{devtools, webview2_env, DevToolsError, ShellError};

/// What [`begin`] does for this build.
#[derive(Debug, Clone)]
pub struct BootOptions {
    /// Run the instance claim. `false` (an automation build) skips only the claim.
    pub claim_instance: bool,
    /// WebView2 profile for this process, applied on Windows only. `None` leaves the environment
    /// alone, for an app that sets the folder on its window builder. A missing folder is created
    /// with default permissions; an app that wants a private folder prepares it before [`begin`].
    pub webview_profile: Option<webview2_env::ProfileEnv>,
}

/// The result of [`begin`].
#[must_use = "the claim decides whether this process may go on"]
pub struct Boot<C> {
    /// What the app's claim returned. `None` when `claim_instance` is off. Keep it for the whole run.
    pub claim: Option<C>,
    /// Whether the WebView2 profile was applied. The app decides if a failure matters.
    pub webview_profile: Result<(), ShellError>,
}

/// Start-up steps in their fixed order: the DevTools process-start guard, the WebView2 profile,
/// `before_claim`, then `claim`. Call it before the database, any webview and any thread that reads
/// the environment. Run a private worker before this call.
///
/// `before_claim` runs even when the claim is off. When the guard refuses, nothing else runs. On
/// Windows the profile's user data folder is also given to the debug-port check.
pub fn begin<C>(
    options: BootOptions,
    before_claim: impl FnOnce(),
    claim: impl FnOnce() -> C,
) -> Result<Boot<C>, DevToolsError> {
    devtools::guard_process_start()?;
    let webview_profile = match options.webview_profile.filter(|_| cfg!(windows)) {
        Some(profile) => {
            if let Some(folder) = &profile.user_data_folder {
                devtools::register_user_data_dir(folder);
            }
            webview2_env::apply(&profile)
        }
        None => Ok(()),
    };
    before_claim();
    Ok(Boot {
        claim: options.claim_instance.then(claim),
        webview_profile,
    })
}
