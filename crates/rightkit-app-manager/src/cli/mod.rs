//! Command-line verbs over this crate: `quit`, `force-quit` and the saved uninstall plan
//! commands. The app names its command and product and prints.

#[cfg(any(unix, windows))]
pub mod apps;
pub mod process;
#[cfg(unix)]
pub mod uninstall;
#[cfg(windows)]
pub mod uninstall_windows;

pub use rightkit_app_cli::args::{CliFailure, take_flag};
