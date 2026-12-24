//! Host-independent policy for a file-name index: what to leave out, how to read an ignore file,
//! how many crawl workers one crawl may use, how health reasons settle into a state, and the
//! one-line description of what is being indexed. Nothing here opens the index; a host calls these
//! with its own settings and file names. Moved out of Pulse's `disk_index.rs`.

use std::path::{Path, PathBuf};

/// Excluded folders when the host has no setting of its own: build output, dependency folders,
/// caches and tool scratch. They come in addition to the crate's built-in set.
pub const DEFAULT_EXCLUDES: &[&str] = &[
    "target",
    "node_modules",
    ".git/objects",
    "DerivedData",
    ".build",
    "build",
    "dist",
    "Library/Caches",
    "Library/Logs",
    ".Trash",
    ".gradle",
    ".cache",
    "__pycache__",
    "venv",
    ".venv",
    ".rightkit-managed",
    ".rustright",
    ".build-home",
];

/// Whether `name` has one of `exts` (lowercase, no dot) and is not a bare dot-file.
pub fn extension_is(name: &str, exts: &[String]) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, found)| {
        !stem.is_empty() && exts.iter().any(|ext| found.eq_ignore_ascii_case(ext))
    })
}

/// Moves a health record to the state `next` describes. The record is `state` ("healthy" or
/// "unhealthy"), its `reasons` (sorted, no repeats, stable text with no changing numbers) and
/// `since` (Unix seconds, when the state last changed). `since` changes only when the state does,
/// so it stays the start of an unhealthy period while its reasons change. True when the state or
/// the reason set changed.
pub fn settle_health(
    state: &mut String,
    reasons: &mut Vec<String>,
    since: &mut i64,
    mut next: Vec<String>,
    now: i64,
) -> bool {
    next.sort();
    next.dedup();
    if next == *reasons {
        return false;
    }
    let wanted = if next.is_empty() {
        "healthy"
    } else {
        "unhealthy"
    };
    if wanted != state.as_str() {
        *state = wanted.into();
        *since = now;
    }
    *reasons = next;
    true
}

/// Workers for one crawl: what the crate asked for, at most 8 and at most half the CPUs. The crate
/// draws its own crawl threads from a process-wide budget of 8 that it does not expose, so a pool
/// outside the crate applies the cap itself.
pub fn crawl_threads(asked: usize) -> usize {
    let cpus = std::thread::available_parallelism().map_or(4, |n| n.get());
    asked.clamp(1, (cpus / 2).clamp(1, 8))
}

/// Largest ignore file read.
pub const IGNORE_FILE_MAX: u64 = 256 * 1024;

#[cfg(all(unix, any(target_os = "macos", target_os = "ios")))]
const O_NONBLOCK_NOFOLLOW: i32 = 0x0004 | 0x0100;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
const O_NONBLOCK_NOFOLLOW: i32 = 0o4000 | 0o400000;

/// The outcome of reading an ignore file in a root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IgnoreRead {
    /// No such file.
    Absent,
    /// The file was there and was not read; the text says why (for one log event).
    Skipped(&'static str),
    /// The file's text.
    Text(String),
}

/// Reads `root/<file_name>`: only a regular, non-symlink file of at most [`IGNORE_FILE_MAX`] bytes
/// is read. On Unix it is opened without following links or blocking, and the read is capped, so a
/// FIFO, device or huge file can neither hang nor grow memory.
pub fn read_ignore_file(root: &Path, file_name: &str) -> IgnoreRead {
    use std::io::Read;
    let path = root.join(file_name);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(_) => return IgnoreRead::Absent,
    };
    if !meta.file_type().is_file() {
        return IgnoreRead::Skipped("not a regular file");
    }
    if meta.len() > IGNORE_FILE_MAX {
        return IgnoreRead::Skipped("larger than 256 KiB");
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(O_NONBLOCK_NOFOLLOW);
    }
    let Ok(file) = options.open(&path) else {
        return IgnoreRead::Skipped("cannot open");
    };
    if !file.metadata().is_ok_and(|m| m.file_type().is_file()) {
        return IgnoreRead::Skipped("not a regular file");
    }
    let mut bytes = Vec::new();
    if file.take(IGNORE_FILE_MAX).read_to_end(&mut bytes).is_err() {
        return IgnoreRead::Skipped("read failed");
    }
    IgnoreRead::Text(String::from_utf8_lossy(&bytes).into_owned())
}

/// Ignore-file lines as exclude globs: `#` comments and blank lines skipped, a leading `/` and a
/// trailing `/` removed, `**/` dropped (a glob matches wherever its components appear). A `!`
/// negation is not supported and is skipped.
pub fn ignore_patterns(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('!'))
        .map(|l| {
            l.trim_start_matches('/')
                .trim_end_matches('/')
                .replace("**/", "")
                .replace('\\', "/")
        })
        .filter(|l| !l.is_empty())
        .collect()
}

/// Exclude globs with `\` written as `/`. `setting` is the host's list, or `None` for
/// [`DEFAULT_EXCLUDES`]; `ignore_text` is the text of the root's ignore file, if one was read.
pub fn exclude_patterns(setting: Option<Vec<String>>, ignore_text: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = match setting {
        Some(list) => list,
        None => DEFAULT_EXCLUDES.iter().map(|s| (*s).to_string()).collect(),
    };
    for line in out.iter_mut() {
        *line = line.replace('\\', "/");
    }
    if let Some(text) = ignore_text {
        out.extend(ignore_patterns(text));
    }
    out
}

/// The status line for an index scope: "Indexing: home, /Applications, /Volumes/D; excluding 12
/// patterns (...)". `excluded` is the number of editable exclude patterns, `whole_disk` whether the
/// scope is the whole disk, and `is_home` names the roots shown as "home".
pub fn scope_label(
    roots: &[PathBuf],
    excluded: usize,
    whole_disk: bool,
    is_home: &dyn Fn(&Path) -> bool,
) -> String {
    if whole_disk {
        let extra = roots.iter().filter(|r| r.as_os_str() != "/").count();
        return if extra == 0 {
            format!("Indexing: whole disk; excluding {excluded} patterns")
        } else {
            format!("Indexing: whole disk (/ and {extra} more); excluding {excluded} patterns")
        };
    }
    let names: Vec<String> = roots
        .iter()
        .map(|r| {
            if is_home(r) {
                "home".to_string()
            } else {
                r.to_string_lossy().into_owned()
            }
        })
        .collect();
    format!(
        "Indexing: {}; excluding {excluded} patterns (the built-in excludes always apply)",
        names.join(", ")
    )
}

/// A [`scope_label`] line without its leading `Indexing: `; other text is returned as given.
pub fn bare_scope(label: &str) -> &str {
    label.strip_prefix("Indexing: ").unwrap_or(label)
}

/// Longest pause a [`TripLadder`] sets, in minutes.
pub const TRIP_PAUSE_MAX_MINUTES: u64 = 24 * 60;

/// The breaker a host keeps for an index that uses too much: each trip pauses it for twice as long
/// as the one before, and the last allowed trip switches it off. The host stores the fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TripLadder {
    pub trips: u32,
    /// Unix seconds.
    pub paused_until: Option<i64>,
    pub pause_minutes: u64,
    pub auto_off: bool,
    pub reason: String,
}

impl TripLadder {
    pub const fn new() -> TripLadder {
        TripLadder {
            trips: 0,
            paused_until: None,
            pause_minutes: 0,
            auto_off: false,
            reason: String::new(),
        }
    }

    /// Records one trip at `now` (Unix seconds). `max_trips` switches off; otherwise the pause is
    /// `base_minutes` doubled per earlier trip, at most [`TRIP_PAUSE_MAX_MINUTES`].
    pub fn trip(&mut self, reason: &str, max_trips: u32, base_minutes: u64, now: i64) {
        self.trips += 1;
        self.reason = reason.to_string();
        if self.trips >= max_trips {
            self.auto_off = true;
            self.paused_until = None;
        } else {
            let minutes = (base_minutes << (self.trips - 1).min(10)).min(TRIP_PAUSE_MAX_MINUTES);
            self.pause_minutes = minutes;
            self.paused_until = Some(now + i64::try_from(minutes * 60).unwrap_or(i64::MAX / 2));
        }
    }

    /// True when there is anything for a reset to clear.
    pub fn is_tripped(&self) -> bool {
        self.trips > 0 || self.paused_until.is_some() || self.auto_off
    }
}

#[cfg(test)]
mod trip_ladder_tests {
    use super::*;

    #[test]
    fn each_trip_doubles_the_pause_and_the_last_switches_off() {
        let mut ladder = TripLadder::new();
        assert!(!ladder.is_tripped());
        ladder.trip("cpu", 3, 5, 1_000);
        assert_eq!(
            (ladder.pause_minutes, ladder.paused_until),
            (5, Some(1_300))
        );
        ladder.trip("cpu", 3, 5, 2_000);
        assert_eq!(
            (ladder.pause_minutes, ladder.paused_until),
            (10, Some(2_600))
        );
        ladder.trip("memory", 3, 5, 3_000);
        assert!(ladder.auto_off);
        assert_eq!(ladder.paused_until, None);
        assert_eq!(ladder.reason, "memory");
        assert!(ladder.is_tripped());
    }

    #[test]
    fn the_pause_is_capped_at_a_day() {
        let mut ladder = TripLadder::new();
        for _ in 0..20 {
            ladder.trip("cpu", 100, 60, 0);
        }
        assert_eq!(ladder.pause_minutes, TRIP_PAUSE_MAX_MINUTES);
    }
}

#[cfg(test)]
mod bare_scope_tests {
    use super::*;

    #[test]
    fn the_label_prefix_is_dropped() {
        let label = scope_label(&[], 0, true, &|_| false);
        assert_eq!(bare_scope(&label), "whole disk; excluding 0 patterns");
        assert_eq!(bare_scope("home"), "home");
    }
}
