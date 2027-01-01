//! One backend per OS. Each has `Controls` with `new`, `attach`, `set_track`, `set_state` and `set_volume`;
//! dropping it detaches.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use self::windows::Controls;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::Controls;

#[cfg(target_os = "linux")]
mod mpris;
#[cfg(target_os = "linux")]
pub(crate) use mpris::Controls;
