//! Disk usage scanning and safe cleanup: a bounded, symlink-safe filesystem scan with volume and
//! snapshot identity, cleanup rules with evidence, reclaimable-space findings, duplicate detection,
//! folder growth history, a crash-safe snapshot store and an applied-cleanup activity log.
//!
//! The platform layer (`platform`) reads native file and volume identity (statfs/getattrlistbulk on
//! macOS, `GetFileInformationByHandleEx` on Windows) without following links or reading file data.

pub mod activity;
pub mod cleanup;
pub mod cleanup_runs;
pub mod cleanup_scan;
pub mod cli;
#[cfg(feature = "encode")]
pub mod compress_run;
pub mod compression;
pub mod drive_list;
pub mod duplicates;
#[cfg(windows)]
pub mod eject_windows;
pub mod excluded_scan;
pub mod export;
pub mod find_answer;
pub mod folder_growth;
pub mod folder_index;
pub mod history;
#[cfg(windows)]
pub mod installer_card;
pub mod item_actions;
pub mod live_refresh;
pub mod managed_sources;
pub mod model;
pub mod platform;
pub mod refresh_schedule;
pub mod rules;
pub mod scan;
pub mod scan_summary;
pub mod snapshot;
pub mod storage_browser;
pub mod storage_index;
pub mod storage_search;
pub mod store;
pub mod volumes;

pub use model::*;
pub use scan::{FilesystemProvider, StdFilesystemProvider, scan, scan_paths, scan_with_provider};

// Check branch only: selects this crate for a hosted run; never merged.
