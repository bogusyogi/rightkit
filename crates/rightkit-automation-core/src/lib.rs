//! rightkit-automation-core: the OS backends and shared types under `rightkit-automation` and
//! `rightkit-automation-desktop`: the data model, the `platform::Platform` seam, safety policy,
//! capture and redaction, and the macOS (AX) and Windows (UIA) primitives.
//! Apps depend on `rightkit-automation`, which re-exports all of it at the same paths.

pub mod capture_safety;
pub mod clipboard;
pub mod events;
pub mod foreign;
pub mod json;
pub mod keys;
pub mod marker;
pub mod media_keys;
pub mod model;
pub mod platform;
pub mod png;
pub mod policy;
pub mod proof;
pub mod redact;
pub mod screen;
pub mod secret;
pub mod text_select;
pub mod uia_text;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod win;

pub use model::*;
