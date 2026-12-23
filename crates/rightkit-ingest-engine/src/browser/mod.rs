//! Browser foundation for article and carousel extraction.
//!
//! `HeadlessBrowser` is implemented by `ManagedBrowser`, which drives rightkit-browser
//! (Chrome DevTools Protocol, Chrome for Testing) behind a synchronous interface.

mod managed;
pub mod pin;

pub use managed::ManagedBrowser;
pub use rightkit_web_extract::browser::{BrowserConfig, HeadMode, HeadlessBrowser, HostPin};

// Public helper used by extraction (not backend-specific).
pub use rightkit_media_fetch::detect::instagram_shortcode;

// Shared constants / helpers for parity.
pub const COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);

/// The browser backend for `config`. Chrome starts on the first `open`.
pub fn new_backend(config: BrowserConfig) -> Box<dyn HeadlessBrowser> {
    Box::new(ManagedBrowser::from_config(config))
}
