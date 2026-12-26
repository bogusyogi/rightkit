//! A supervisor for a live index over several folders or volumes: scope, crawl, change feed,
//! resource watch and the pause-and-switch-off breaker. The host gives it settings, storage,
//! reporting and wording through [`Host`]. The running part is macOS only; the status types are
//! on every platform so one wire format serves them all.

use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(target_os = "macos")]
mod run;
#[cfg(not(target_os = "macos"))]
mod system;
#[cfg(target_os = "macos")]
pub use run::{search, sizes, start, status};
#[cfg(not(target_os = "macos"))]
pub use system::{
    system_launcher_search, system_search, system_sizes, system_status, SYSTEM_SOURCE,
};

pub(crate) static INDEX_HEAP: AtomicU64 = AtomicU64::new(0);
pub(crate) static INDEX_BACKOFF_FOLDERS: AtomicU64 = AtomicU64::new(0);
pub(crate) static INDEX_ENTRIES: AtomicU64 = AtomicU64::new(0);

/// Heap bytes, folders backing off and entries, as of the last health tick.
pub fn memory_counts() -> (u64, u64, u64) {
    (
        INDEX_HEAP.load(Ordering::Relaxed),
        INDEX_BACKOFF_FOLDERS.load(Ordering::Relaxed),
        INDEX_ENTRIES.load(Ordering::Relaxed),
    )
}

#[derive(Serialize, Clone, PartialEq)]
pub struct Health {
    pub state: String,
    pub reasons: Vec<String>,
    pub since: i64,
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub fn healthy_since(since: i64) -> Health {
    Health {
        state: "healthy".into(),
        reasons: Vec::new(),
        since,
    }
}

pub fn settle(health: &mut Health, reasons: Vec<String>, now: i64) -> bool {
    crate::policy::settle_health(
        &mut health.state,
        &mut health.reasons,
        &mut health.since,
        reasons,
        now,
    )
}

pub struct Found {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub bytes: u64,
}

#[derive(Serialize, Clone)]
pub struct VolumeStatus {
    pub mount_point: String,
    pub state: String,
    pub entries: usize,
    pub crawl_ms: u64,
    pub resumed_from_snapshot: bool,
    pub full_disk_access: bool,
    pub partial: bool,
    pub unreadable_dirs: usize,
    pub error: Option<String>,
    pub health: Option<Health>,
}

#[derive(Serialize)]
pub struct DiskIndexStatus {
    pub supported: bool,
    pub volumes: Vec<VolumeStatus>,
    pub health: Option<Health>,
    pub mode: String,
    pub resume_at: Option<i64>,
    pub note: Option<String>,
    pub details: Vec<String>,
    pub scope: String,
}

#[derive(Serialize)]
pub struct IndexedSize {
    pub path: String,
    pub known: bool,
    pub allocated: u64,
    pub allocated_unique: u64,
    pub logical: u64,
    pub files: u64,
}

impl IndexedSize {
    pub fn unknown(path: &str) -> IndexedSize {
        IndexedSize {
            path: path.to_string(),
            known: false,
            allocated: 0,
            allocated_unique: 0,
            logical: 0,
            files: 0,
        }
    }
}

#[derive(Serialize)]
pub struct NameHit {
    pub path: String,
    pub is_dir: bool,
}

#[derive(Serialize)]
pub struct NameSearch {
    pub ready: bool,
    pub rows: Vec<NameHit>,
}

/// How many hits to ask the index for, so that `limit` are left after the folder filter.
pub fn name_fetch(limit: usize, folders: &[String]) -> usize {
    if folders.is_empty() {
        limit
    } else {
        (limit * 20).min(8000)
    }
}

/// The hits below one of `folders` (all of them when `folders` is empty), at most `limit`. No
/// hit list means the index is not ready.
pub fn names_within(found: Option<Vec<Found>>, limit: usize, folders: &[String]) -> NameSearch {
    let Some(found) = found else {
        return NameSearch {
            ready: false,
            rows: Vec::new(),
        };
    };
    let rows = found
        .into_iter()
        .filter(|f| folders.is_empty() || folders.iter().any(|d| f.path.starts_with(d)))
        .take(limit)
        .map(|f| NameHit {
            path: f.path.to_string_lossy().into_owned(),
            is_dir: f.is_dir,
        })
        .collect();
    NameSearch { ready: true, rows }
}

/// Content hits below each of `folders` in turn, at most `limit` in all, clamped to 1..=500. A
/// folder that fails is reported to `failed` and the rest are still searched. Only Windows Search
/// offers it; elsewhere the answer is "not ready".
#[cfg(windows)]
pub fn contents_within(
    query: &str,
    limit: usize,
    folders: &[String],
    failed: &mut dyn FnMut(&crate::Error),
) -> NameSearch {
    let limit = limit.clamp(1, 500);
    let mut ready = false;
    let mut rows: Vec<NameHit> = Vec::new();
    for folder in folders {
        let options = crate::SearchOptions {
            limit: limit - rows.len(),
            scope: Some(PathBuf::from(folder)),
        };
        if options.limit == 0 {
            break;
        }
        match crate::search_contents(query, &options) {
            Ok(hits) => {
                ready = true;
                rows.extend(hits.into_iter().map(|found| NameHit {
                    is_dir: found.hit.item.kind == crate::EntryKind::Dir,
                    path: found.hit.item.path.to_string_lossy().into_owned(),
                }));
            }
            Err(error) => failed(&error),
        }
    }
    NameSearch { ready, rows }
}

#[cfg(not(windows))]
pub fn contents_within(
    _query: &str,
    _limit: usize,
    _folders: &[String],
    _failed: &mut dyn FnMut(&crate::Error),
) -> NameSearch {
    NameSearch {
        ready: false,
        rows: Vec::new(),
    }
}

/// A list setting: the strings of a JSON array, trimmed, empty ones dropped. `None` when the
/// setting is absent or not an array.
pub fn string_list(value: Option<serde_json::Value>) -> Option<Vec<String>> {
    let value = value?;
    let items = value.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|v| v.as_str())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect(),
    )
}

/// Name search below `folders`. `limit` is clamped to 1..=500; `search` is asked for enough hits
/// that `limit` are left after the folder filter.
pub fn search_names_with(
    limit: usize,
    folders: &[String],
    search: impl FnOnce(usize) -> Option<Vec<Found>>,
) -> NameSearch {
    let limit = limit.clamp(1, 500);
    let found = search(name_fetch(limit, folders));
    names_within(found, limit, folders)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// The host's limits, read again at each use so a changed setting applies at once.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub auto_pause: bool,
    pub max_trips: u32,
    pub pause_minutes: u64,
    pub cpu_percent: f64,
    pub footprint_mb: f64,
    pub write_mb_per_hour: f64,
}

/// What the supervisor asks of the program it runs in.
pub trait Host: Send + Sync {
    /// The user's on/off switch for the index.
    fn enabled(&self) -> bool;
    /// Turns that switch off, after the breaker gave up.
    fn switch_off(&self);
    fn limits(&self) -> Limits;
    fn whole_disk(&self) -> bool;
    fn chosen_volumes(&self) -> Option<Vec<String>>;
    fn exclude_setting(&self) -> Option<Vec<String>>;
    /// The per-folder ignore file name.
    fn ignore_file(&self) -> &str;
    fn home(&self) -> PathBuf;
    fn mounts(&self) -> Vec<String>;
    fn is_disk_image(&self, mount: &str) -> bool;
    /// The folder that holds one index store per scope root.
    fn store_root(&self) -> PathBuf;
    /// The host's own state folder, never indexed.
    fn private_dir(&self) -> PathBuf;
    /// Deletes a store folder. The host's deletion rules apply.
    fn remove_tree(&self, path: &std::path::Path) -> std::io::Result<()>;
    fn load_ladder(&self) -> Option<Vec<u8>>;
    fn save_ladder(&self, bytes: &[u8]);
    fn write_health(&self, bytes: &[u8]) -> std::io::Result<()>;
    fn publish_health(&self, payload: serde_json::Value);
    fn health_changed(&self, state: &str, reasons: &[String]);
    /// Folders whose contents changed; `stale` means anything may have.
    fn changed(&self, folders: Vec<String>, stale: bool);
    fn report(&self, level: Level, event: &str, fields: serde_json::Value);
    fn log(&self, line: &str);
    /// A step whose failure is recorded and otherwise ignored; a missing target is not one.
    fn gone(&self, step: &str, result: std::io::Result<()>);
    fn spawn_failed(&self, error: std::io::Error);
    /// Called first on each thread that holds index memory.
    fn index_thread(&self) {}
    fn thread_name(&self) -> &str;
    /// What the reasons call this process, as in `"<label> CPU above 100% for 10 min"`.
    fn process_label(&self) -> &str;
    fn empty_scope_note(&self) -> String;
    fn off_note(&self, trips: u32, reason: &str) -> String;
}

/// The names of the host's settings that hold the index limits.
pub struct LimitKeys<'a> {
    pub auto_pause: &'a str,
    pub max_trips: &'a str,
    pub pause_minutes: &'a str,
    pub cpu_percent: &'a str,
    pub footprint_mb: &'a str,
    pub write_mb_per_hour: &'a str,
}

impl Limits {
    /// The limits the settings say, each with its default and floor. `flag` and `number` answer
    /// the named setting; `number` answers the value passed with it when it is not set.
    pub fn from_settings(
        keys: &LimitKeys<'_>,
        flag: impl Fn(&str) -> bool,
        number: impl Fn(&str, f64) -> f64,
    ) -> Self {
        Self {
            auto_pause: flag(keys.auto_pause),
            max_trips: (number(keys.max_trips, 3.0) as u32).max(1),
            pause_minutes: (number(keys.pause_minutes, 5.0) as u64).max(1),
            cpu_percent: number(keys.cpu_percent, 100.0),
            footprint_mb: number(keys.footprint_mb, 512.0),
            write_mb_per_hour: number(keys.write_mb_per_hour, 2048.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_hits_are_kept_inside_the_folders() {
        let found = |path: &str| Found {
            path: path.into(),
            name: String::new(),
            is_dir: false,
            bytes: 0,
        };
        let hits = names_within(Some(vec![found("/a/x"), found("/b/y")]), 5, &["/b".into()]);
        assert!(hits.ready);
        assert_eq!(hits.rows.len(), 1);
        assert_eq!(hits.rows[0].path, "/b/y");
        assert!(!names_within(None, 5, &[]).ready);
        assert_eq!(
            (name_fetch(10, &[]), name_fetch(500, &["/b".into()])),
            (10, 8000)
        );
    }

    #[test]
    fn health_settles_from_healthy_and_back() {
        let mut health = healthy_since(10);
        assert!(!settle(&mut health, Vec::new(), 20));
        assert_eq!(health.since, 10);
        assert!(settle(&mut health, vec!["slow".into()], 30));
        assert_eq!((health.state.as_str(), health.since), ("unhealthy", 30));
        assert!(settle(&mut health, Vec::new(), 40));
        assert_eq!((health.state.as_str(), health.since), ("healthy", 40));
    }
}
