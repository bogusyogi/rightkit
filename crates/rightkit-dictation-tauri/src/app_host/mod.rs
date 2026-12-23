//! What an application needs around the runtime, built from its own values: the standard
//! [`crate::host::DictationHost`], the pill's button actions and the macOS menu bar helper.

#[cfg(all(feature = "tray", target_os = "macos"))]
pub mod menubar;
#[cfg(all(feature = "tauri", not(any(target_os = "ios", target_os = "android"))))]
pub mod pill_actions;
pub mod standard;
