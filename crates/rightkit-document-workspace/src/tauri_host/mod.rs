//! The Tauri host of a document viewer (feature `tauri-host`): the IPC commands over this crate's
//! command bodies, the path broker over the shell's, the watchers that emit to the webview, and the
//! native dialogs, PDF, OCR and HTML-preview commands.
//!
//! The app describes itself once in a [`DocumentHost`] and passes it to [`manage`], manages a
//! [`path_broker::PathBroker`] in its setup, manages [`crate::Db`] and the `Option<Degraded>` of
//! its open, and names the commands in its handler list by their module path, for example
//! `rightkit_document_workspace::tauri_host::document_io::read_document`.
//!
//! The commands emit `file-changed`, `explorer:changed` and `folder-search-batch`.

use std::path::PathBuf;

use rightkit_logs::Level;
use rightkit_tauri_shell::site::SitePolicy;

use crate::settings::SettingsStore;
use crate::WorkspaceError;

pub mod dialogs;
pub mod document_io;
pub mod explorer;
pub mod external;
pub mod folder_search;
pub mod html_assets;
pub mod image_viewer;
pub mod library;
pub mod markdown;
pub mod ocr;
pub mod path_broker;
pub mod pdf_adapter;
pub mod pdf_tools;
pub mod persistence_status;
pub mod remote_images;
pub mod save_page_as_pdf;
pub mod settings;
pub mod system_fonts;
pub mod watcher;

/// Where the host's diagnostics go.
#[derive(Clone, Copy)]
pub struct LogSink {
    /// Record `event`, at `level`, with a free-form detail.
    pub detail: fn(event: &str, level: Level, detail: &str),
    /// Record a step whose failure changes nothing for the caller.
    pub failure: fn(event: &str, error: &str),
}

impl LogSink {
    pub(crate) fn note_failure<T, E: std::fmt::Display>(&self, event: &str, result: Result<T, E>) {
        if let Err(error) = result {
            (self.failure)(event, &error.to_string());
        }
    }
}

/// The names the native file dialogs show.
#[derive(Clone, Copy)]
pub struct DialogLabels {
    pub documents: &'static str,
    pub markdown: &'static str,
    pub html: &'static str,
    pub word: &'static str,
    pub pdf: &'static str,
    pub image: &'static str,
    pub text: &'static str,
    /// The title of the folder picker for an HTML document's site root.
    pub choose_site_root: &'static str,
}

/// What the app supplies about itself.
pub struct DocumentHost {
    /// The product name in user-facing wording.
    pub app_name: &'static str,
    /// The home folder listed in the explorer's locations, when known.
    pub home: Option<PathBuf>,
    /// True when `home` is an isolated stand-in; see [`crate::explorer::HomeLocation`].
    pub home_isolated: bool,
    /// Which files mark a site root, and which names a site refuses.
    pub site_policy: SitePolicy,
    /// The containment policy of relative links, assets and scripts.
    pub asset_policy: SitePolicy,
    /// The store behind `settings_get` / `settings_set`.
    pub explorer_record: fn() -> &'static SettingsStore,
    /// The private argv switch that selects the OCR worker (macOS).
    pub ocr_worker_arg: &'static str,
    pub log: LogSink,
    pub dialogs: DialogLabels,
    /// The header carrying the hex-encoded UTF-8 target path of a raw-body save.
    pub write_path_header: &'static str,
}

/// Put the host description and the state the commands keep into the app. The path broker, the
/// database and its `Option<Degraded>` are the app's to manage.
pub fn manage<R: tauri::Runtime>(
    builder: tauri::Builder<R>,
    host: DocumentHost,
) -> tauri::Builder<R> {
    builder
        .manage(host)
        .manage(ocr::Ocr::default())
        .manage(crate::markdown_resources::MarkdownAssetTransactions::default())
        .manage(remote_images::MarkdownRemoteImages::default())
        .manage(crate::FileWatchState::default())
        .manage(crate::ExplorerWatchState::new())
        .manage(crate::folder_search::FolderSearches::default())
        .manage(rightkit_pdf::save::PdfSaveTokenStore::default())
}

/// Run a command body on the blocking pool: none of them belongs on the IPC thread.
pub(crate) async fn blocking<T, F>(job: F) -> Result<T, WorkspaceError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, WorkspaceError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|e| WorkspaceError::Other(e.to_string()))?
}
