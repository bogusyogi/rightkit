//! `rightkit-document-workspace` (Rust side): the persistent store behind a document viewer's
//! workspace: recent files, pins (files and explorer folders), per-document view state and the
//! open-tab session, with corruption quarantine and a purge of every stored path.
//!
//! The host app chooses the database path and passes it to [`Db::open_path`].
//!
//! It also holds the command bodies a viewer app wraps in its IPC layer: [`library`] (recent
//! files, pins, view state, session), [`document_io`] (read, write, copy, sibling images, file
//! watching), [`explorer`] (locations, directory listings, folder watches),
//! [`markdown_resources`] (reference inspection and pasted assets) and [`settings`] (the durable
//! settings document). The functions are synchronous and return [`WorkspaceError`]. The host
//! supplies three seams: [`PathGrants`] (which paths the webview may read or write),
//! [`DocumentBackend`] (format classification and document IO) and [`WorkspaceWatcher`] (OS
//! watchers). A host runs the functions on its blocking pool behind its IPC layer; a Tauri host
//! takes those wrappers, the broker adapter and the watchers from `tauri_host` (feature
//! `tauri-host`).

#[cfg(feature = "docs-backend")]
pub mod docs_backend;
pub mod document_io;
pub mod documents;
pub mod error;
pub mod explorer;
pub mod folder_search;
pub mod grants;
pub mod image_commands;
pub mod image_decode;
pub mod image_exif;
pub mod image_external;
#[cfg(target_os = "macos")]
pub mod image_system_macos;
#[cfg(windows)]
pub mod image_system_windows;
pub mod inline_assets;
pub mod legacy_import;
pub mod library;
mod links;
pub mod markdown_index;
pub mod markdown_resources;
mod path_text;
#[cfg(feature = "remote-images")]
pub mod remote_images;
pub mod settings;
pub mod store;
#[cfg(feature = "tauri-host")]
pub mod tauri_host;
pub mod watch;

#[cfg(feature = "docs-backend")]
pub use docs_backend::DocsBackend;
pub use documents::{DocumentBackend, FileFingerprint, RawDocument, WriteDocumentResult};
pub use error::{broker_error, WorkspaceError};
pub use grants::{authorize_existing_for_read, PathGrants};
pub use rightkit_db::Degraded;
pub use store::{Db, FileEntry, PinEntry, ViewState};
pub use watch::{ExplorerWatchState, FileWatchState, WorkspaceWatcher};
