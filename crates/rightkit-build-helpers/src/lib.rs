//! Helpers for an app's build scripts. Every path, program name, library name and framework comes
//! from the caller; nothing here names a product.
//!
//! Depend on this crate from `[build-dependencies]` only.

pub mod env;
pub mod swift;
pub mod tauri;
pub mod windows;
