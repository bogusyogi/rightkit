//! Command-line verbs over this crate: `quit`, `force-quit` and the saved uninstall plan
//! commands. The app names its command and product and prints.

#[cfg(any(unix, windows))]
pub mod apps;
pub mod pages;
pub mod process;
#[cfg(unix)]
pub mod uninstall;
#[cfg(windows)]
pub mod uninstall_windows;

pub use rightkit_app_cli::args::{CliFailure, take_flag};

/// What `uninstall-apply` answers where there is no saved plan to apply.
pub const UNINSTALL_APPLY_UNIX_ONLY: &str =
    "uninstall-apply is macOS only; on Windows `apps uninstall` starts the app's own uninstaller";

/// Where there is no saved plan, `uninstall-plan <app> …` is `apps uninstall <app> …` with any
/// `--yes` dropped, so it can only be a dry run.
pub fn dry_run_uninstall(mut arguments: Vec<String>) -> Vec<String> {
    arguments.retain(|a| a != "--yes");
    arguments.insert(0, "uninstall".into());
    arguments
}
