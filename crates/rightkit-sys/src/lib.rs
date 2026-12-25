pub mod heap;
pub mod host;
pub mod process;
pub mod thread;

#[cfg(unix)]
pub mod stop_signal;

#[cfg(windows)]
pub mod console;
#[cfg(windows)]
pub mod win;
#[cfg(windows)]
pub mod win_event;
#[cfg(all(windows, feature = "windows-api"))]
pub mod win_token;

#[cfg(target_os = "macos")]
pub mod darwin;

// Check branch only: selects this crate for a hosted run; never merged.
