//! The Tauri side of a desktop ingestion app over `rightkit-ingest-protocol`: the window shell, its
//! commands, the engine supervisor, and the licence, agreement, sync and diagnostics wiring. The app
//! supplies a [`shell_config::ShellConfig`] and calls [`startup::start`].

pub mod asset_scope;
pub mod auth;
pub mod auth_cookies;
pub mod browser;
pub mod cloud_sync;
pub mod commands;
pub mod commands_images;
pub mod commands_playlist;
pub mod commands_release;
pub mod contract;
pub mod diagnostics;
mod engine_paths;
pub mod engine_supervisor;
mod engine_supervisor_frames;
pub mod inapp_sign_in;
mod legal_host;
pub mod license;
pub mod logging;
pub mod playback;
pub mod queue;
pub mod runtime_paths;
pub mod shell_config;
pub mod startup;

/// The app's sentences.
pub(crate) fn text() -> &'static rightkit_ingest_protocol::host::IngestText {
    #[cfg(test)]
    test_support::install_for_tests();
    &rightkit_ingest_protocol::host::host().text
}
#[cfg(test)]
mod test_support;
