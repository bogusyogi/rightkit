//! The same search and status surface where there is no live index of our own: Windows Search on
//! Windows, nothing elsewhere.

use super::{DiskIndexStatus, Found, IndexedSize};

#[cfg(windows)]
pub const SYSTEM_SOURCE: &str = "windows_search";
#[cfg(not(windows))]
pub const SYSTEM_SOURCE: &str = "none";

/// Storage search: hits pass the whole-disk exclude filter (`excludes` is the host's list
/// setting, `ignore_file` its ignore file name), and no hit at all answers `None` so the caller
/// falls back to its own scan.
#[cfg(windows)]
pub fn system_search(
    query: &str,
    limit: usize,
    exts: &[String],
    excludes: impl FnOnce() -> Option<serde_json::Value>,
    ignore_file: &str,
) -> Option<Vec<Found>> {
    if query.trim().is_empty() {
        return None;
    }
    let filter = crate::WholeDiskFilter::load(super::string_list(excludes()), ignore_file);
    let found = hits(query, limit, exts, Some(&filter))?;
    if found.is_empty() {
        return None;
    }
    Some(found)
}

#[cfg(not(windows))]
pub fn system_search(
    _query: &str,
    _limit: usize,
    _exts: &[String],
    _excludes: impl FnOnce() -> Option<serde_json::Value>,
    _ignore_file: &str,
) -> Option<Vec<Found>> {
    None
}

/// Launcher search: unfiltered.
#[cfg(windows)]
pub fn system_launcher_search(query: &str, limit: usize) -> Option<Vec<Found>> {
    if query.trim().is_empty() {
        return None;
    }
    hits(query, limit, &[], None)
}

#[cfg(not(windows))]
pub fn system_launcher_search(_query: &str, _limit: usize) -> Option<Vec<Found>> {
    None
}

#[cfg(windows)]
fn hits(
    query: &str,
    limit: usize,
    exts: &[String],
    filter: Option<&crate::WholeDiskFilter>,
) -> Option<Vec<Found>> {
    let found = crate::search_found(query, limit, exts, None, filter)?;
    Some(
        found
            .into_iter()
            .map(|hit| Found {
                path: hit.path,
                name: hit.name,
                is_dir: hit.is_dir,
                bytes: hit.bytes,
            })
            .collect(),
    )
}

pub fn system_sizes(paths: &[String]) -> Vec<IndexedSize> {
    paths
        .iter()
        .map(|path| IndexedSize::unknown(path))
        .collect()
}

/// `scope_note` is the host's sentence for what Windows Search covers.
#[cfg(windows)]
pub fn system_status(scope_note: &str) -> DiskIndexStatus {
    let probe = crate::windows_search_status(None);
    let available = probe.available();
    DiskIndexStatus {
        supported: available,
        volumes: Vec::new(),
        health: None,
        mode: if available {
            "windows_search".into()
        } else {
            "unsupported".into()
        },
        resume_at: None,
        note: probe.reason.map(str::to_string),
        details: Vec::new(),
        scope: if available {
            scope_note.into()
        } else {
            String::new()
        },
    }
}

#[cfg(not(windows))]
pub fn system_status(_scope_note: &str) -> DiskIndexStatus {
    DiskIndexStatus {
        supported: false,
        volumes: Vec::new(),
        health: None,
        mode: "unsupported".into(),
        resume_at: None,
        note: None,
        details: Vec::new(),
        scope: String::new(),
    }
}
