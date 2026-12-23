//! Command-line verbs over this crate: `quit`, `force-quit` and the saved uninstall plan
//! commands. The app names its command and product and prints.

pub mod process;
#[cfg(unix)]
pub mod uninstall;
#[cfg(windows)]
pub mod uninstall_windows;

pub use rightkit_disk_cleanup::cli::{CliFailure, take_flag};
