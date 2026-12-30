//! Owner messages and the desktop UI watchdog.

pub mod owner_pipe;
#[cfg(windows)]
pub mod ui_records;
#[cfg(windows)]
pub mod ui_supervisor;

/// Default wait before retrying an exhausted resident engine or UI.
pub const REVIVE_EVERY: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
