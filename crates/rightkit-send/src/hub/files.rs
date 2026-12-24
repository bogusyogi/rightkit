//! The state and command files, and the files a transfer saved.

use super::state::{self, State};
use rightkit_child_process::reveal::{PathScope, open, reveal};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const STATE_FILE: &str = "share-state.json";
const COMMAND_DIR: &str = "share-commands";
const MAX_STATE_BYTES: usize = 4 * 1024 * 1024;

/// The state file's modification time and length, by which a change is noticed.
pub type Stamp = Option<(SystemTime, u64)>;

pub struct Fetched {
    pub stamp: Stamp,
    /// `None` when the file is missing or cannot be read as a state.
    pub state: Option<State>,
    /// Bytes read from disk.
    pub bytes: u64,
}

/// Reads the state file in `dir`. `None` when it has not changed since `known` and `force` is
/// off.
pub fn fetch(dir: &Path, known: Stamp, force: bool) -> Option<Fetched> {
    let path = dir.join(STATE_FILE);
    let stamp = std::fs::metadata(&path)
        .ok()
        .and_then(|m| m.modified().ok().map(|t| (t, m.len())));
    if !force && stamp == known {
        return None;
    }
    let bytes = std::fs::read(&path).ok();
    Some(Fetched {
        stamp,
        bytes: bytes.as_ref().map_or(0, |b| b.len() as u64),
        state: bytes.and_then(|b| state::parse(&b, MAX_STATE_BYTES)),
    })
}

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A number unique in this process, for command file names and request ids.
pub fn next_sequence() -> u64 {
    SEQUENCE.fetch_add(1, Ordering::Relaxed)
}

/// Writes one command for the service. True when the file is in place.
pub fn write_command(dir: &Path, body: &str) -> bool {
    let dir = dir.join(COMMAND_DIR);
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let micros = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros())
        .unwrap_or(0);
    let stamp = format!(
        "{micros:020}-{:08}-{:04}",
        std::process::id(),
        next_sequence()
    );
    let done = dir.join(format!("{stamp}.json"));
    rightkit_fs::atomic_write(&done, body.as_bytes()).is_ok()
}

/// Opens a received file. A path with a quote, or one that is not a file, is refused.
pub fn open_received(path: &str) -> std::io::Result<()> {
    let file = Path::new(path);
    if path.contains('"') || !file.is_file() {
        return Ok(());
    }
    let Some(parent) = file.parent() else {
        return Ok(());
    };
    let Ok(scope) = PathScope::new([parent]) else {
        return Ok(());
    };
    open(file, &scope)
}

/// Shows received files in the file manager: the one file selected, or their folder.
pub fn reveal_received(files: &[String]) -> std::io::Result<()> {
    let existing: Vec<&String> = files
        .iter()
        .filter(|f| Path::new(f.as_str()).exists() && !f.contains('"'))
        .collect();
    let Some(first) = existing.first() else {
        return Ok(());
    };
    let Some(parent) = Path::new(first.as_str()).parent() else {
        return Ok(());
    };
    let Ok(scope) = PathScope::new([parent]) else {
        return Ok(());
    };
    match existing.as_slice() {
        [one] => reveal(Path::new(one.as_str()), &scope),
        _ => open(parent, &scope),
    }
}

/// The received paths that may be dragged out: files that exist and hold no quote.
pub fn draggable(paths: &[String]) -> Vec<PathBuf> {
    paths
        .iter()
        .filter(|path| !path.contains('"') && Path::new(path.as_str()).is_file())
        .map(PathBuf::from)
        .collect()
}

pub fn folder_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

/// A received path as a row names it: the name, and for a file the size `size_text` words.
pub fn sized_label(path: &str, size_text: impl FnOnce(u64) -> String) -> String {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {
            format!("{}  \u{b7}  {}", folder_name(path), size_text(meta.len()))
        }
        _ => folder_name(path),
    }
}

pub fn is_image_path(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "tif" | "tiff"
        )
    })
}

/// How often a host's watcher reads the state file again, and how long it sleeps between.
pub struct Pace {
    last_read: Instant,
    /// How long to wait for the service's signal next.
    pub wait_ms: u32,
}

impl Default for Pace {
    fn default() -> Self {
        Self::new()
    }
}

impl Pace {
    pub fn new() -> Self {
        Self {
            last_read: Instant::now(),
            wait_ms: 250,
        }
    }

    /// Whether to read now, and if so whether to read even an unchanged file. `signalled` is the
    /// service saying it wrote; `nudged` is the host signalling itself, which only asks for a look.
    pub fn read(&mut self, signalled: bool, nudged: bool) -> Option<bool> {
        let force = signalled && !nudged;
        if force || nudged || self.last_read.elapsed() >= Duration::from_secs(1) {
            self.last_read = Instant::now();
            Some(force)
        } else {
            None
        }
    }

    pub fn settle(&mut self, busy: bool) {
        self.wait_ms = if busy { 250 } else { 2000 };
    }
}

#[cfg(test)]
mod tests {
    use super::Pace;

    #[test]
    fn only_the_service_forces_a_read() {
        let mut pace = Pace::new();
        assert_eq!(pace.read(true, false), Some(true));
        assert_eq!(pace.read(true, true), Some(false));
    }
}
