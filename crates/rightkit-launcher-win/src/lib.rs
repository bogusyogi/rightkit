//! Windows launcher services for Start menu and Store apps, open windows, snippet expansion, type-ahead and launcher chat.
//! Install the application's services through `host` and its translation and logging through
//! rightkit-launcher. [`panel`] draws the launcher; the application supplies its colours, metrics, texts, result list and actions.

/// Per-program global shortcuts.
#[cfg(windows)]
pub mod app_keys;

#[cfg(windows)]
pub mod apps;

#[cfg(windows)]
pub mod chat;

/// The strip window over clipboard history.
#[cfg(windows)]
pub mod clip_strip;

#[cfg(windows)]
pub mod host;
/// The launcher panel.
#[cfg(windows)]
pub mod panel;

/// The launcher's result list and actions.
#[cfg(windows)]
pub mod results;

#[cfg(windows)]
pub mod snippets;

#[cfg(windows)]
pub mod store;

#[cfg(windows)]
pub mod type_ahead;
