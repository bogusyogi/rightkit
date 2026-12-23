//! The engine process of a desktop app that ingests web pages, social posts, documents, audio and
//! video: the job queue, extraction, speech and OCR calls, history, sync and the headless command
//! line, over a host-supplied identity.
//!
//! The app's engine binary is one call to [`engine_main`]. The wire protocol is in
//! `rightkit-ingest-protocol`.

use std::path::PathBuf;

pub mod asr;
pub mod browser;
pub mod cloud_sync;
pub mod cloud_sync_bridge;
pub mod cloud_sync_hooks;
pub mod cloud_sync_mapper;
pub mod cloud_sync_runtime;
pub mod cloud_sync_schema;
pub mod cloud_sync_service;
pub mod cloud_sync_settings;
pub mod cloud_sync_transport;
pub use rightkit_library::enrichment;
pub mod event_sink;
pub mod extraction;
pub mod history;
pub mod logging;
pub mod playback;
pub use rightkit_media_fetch::playlist_batch;
pub use rightkit_media_fetch::profile_batch;
mod public_web;
pub mod queue;
pub mod runtime;
mod runtime_checks;
#[cfg(test)]
mod test_bridge;
#[cfg(test)]
mod test_host;
#[cfg(test)]
mod test_zone;

/// The one app-data chain, in `rightkit-ingest-protocol`, shared with the shell.
pub(crate) fn app_data_root() -> PathBuf {
    rightkit_ingest_protocol::app_data_root()
}

/// The app's host values for the batch modules of `rightkit-media-fetch`: its sentences
/// and the id minted for every queued child job.
pub fn with_batch_context<R>(run: impl FnOnce(&playlist_batch::BatchContext<'_>) -> R) -> R {
    let new_id = rightkit_logs::identity::random_uuid;
    run(&playlist_batch::BatchContext {
        text: &rightkit_ingest_protocol::host::host().text.fetch,
        new_id: &new_id,
    })
}

/// A playlist lister that runs the app's yt-dlp command.
pub fn yt_dlp_lister() -> playlist_batch::YtDlpLister {
    playlist_batch::YtDlpLister::with_command(extraction::paths::default_ytdlp_cmd())
}

/// A profile lister that drives the app's managed browser with the sign-in state in `auth`.
pub fn browser_lister(
    auth: &rightkit_ingest_protocol::AuthStateSnapshot,
) -> profile_batch::BrowserLister<'static> {
    profile_batch::BrowserLister::from_auth(auth, &auth_layout(), &extraction::EngineBrowsers)
}

/// The app's sentences.
pub(crate) fn text() -> &'static rightkit_ingest_protocol::host::IngestText {
    #[cfg(test)]
    test_host::install_test_host();
    &rightkit_ingest_protocol::host::host().text
}

/// Where the shell keeps sign-in state on disk: `<app_data>/auth/<platform>` profiles, with the
/// browser kind recorded in the host's marker file inside each profile.
pub(crate) fn auth_layout() -> rightkit_media_fetch::source_auth::AuthLayout {
    rightkit_media_fetch::source_auth::AuthLayout {
        data_root: app_data_root(),
        browser_marker: rightkit_ingest_protocol::host::host()
            .browser_marker
            .to_string(),
    }
}

/// Shared model-store downloads (the OCR model), repair and uninstall.
pub mod model_ops;
pub mod model_report;
mod ocr;
// macOS loads no ONNX Runtime.
#[cfg(not(target_os = "macos"))]
mod ort;
mod process;
pub use process::engine_main;
mod speech;
