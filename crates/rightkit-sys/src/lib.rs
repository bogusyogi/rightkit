pub mod heap;
pub mod host;
pub mod process;
#[cfg(all(
    feature = "system",
    any(windows, target_os = "macos", target_os = "linux")
))]
pub mod system;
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
