//! The history library, served by `rightkit-library`. This module only adapts the app's types:
//! it turns the app's `Settings` into the library's `HistorySettings` and maps the library's
//! rows, pages and details (kind as the host's tag string) onto the wire types, whose `kind`
//! is the app's `Kind`.

use rightkit_ingest_protocol::{
    HistoryPage, HistoryRow, HistorySort, Settings, TranscriptDetail, TranscriptImport,
    TranscriptVariant, TranscriptVariantKind,
};
use rightkit_library::history as library;

pub use library::{
    attach_target_exists, attach_transcript_to_media_staged, db_path_in, merge_history,
    recover_interrupted_attach_publishes, shared_store, sweep_orphan_replays, AttachOutcome,
    AttachTranscript, SharedStore,
};

/// Give the library the app's existing download-folder defaults.
pub(crate) fn history_settings(settings: &Settings) -> rightkit_library::HistorySettings {
    rightkit_library::HistorySettings {
        output_dir: settings.output_dir.clone(),
        downloads_dir: settings.downloads_dir.clone(),
        default_downloads_dir: rightkit_ingest_protocol::download_dir()
            .map(|dir| dir.join(rightkit_ingest_protocol::host::host().data_folder)),
    }
}

pub fn get_history_page(
    settings: &Settings,
    query: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
    sort: Option<HistorySort>,
) -> Result<HistoryPage, String> {
    library::get_history_page(&history_settings(settings), query, cursor, limit, sort)
        .map(HistoryPage::from)
}

pub fn get_transcript(settings: &Settings, id: &str) -> Result<TranscriptDetail, String> {
    library::get_transcript(&history_settings(settings), id).map(TranscriptDetail::from)
}

pub fn get_transcript_full(settings: &Settings, id: &str) -> Result<TranscriptDetail, String> {
    library::get_transcript_full(&history_settings(settings), id).map(TranscriptDetail::from)
}

pub fn get_transcript_variant(
    settings: &Settings,
    id: &str,
    kind: TranscriptVariantKind,
) -> Result<TranscriptVariant, String> {
    library::get_transcript_variant(&history_settings(settings), id, kind)
}

pub fn get_transcript_row(settings: &Settings, id: &str) -> Result<HistoryRow, String> {
    library::get_transcript_row(&history_settings(settings), id).map(HistoryRow::from)
}

pub fn delete_transcript(settings: &Settings, id: &str) -> Result<(), String> {
    library::delete_transcript(&history_settings(settings), id)
}

pub fn import_transcript(settings: &Settings, item: &TranscriptImport) -> Result<String, String> {
    library::import_transcript(&history_settings(settings), item)
}
