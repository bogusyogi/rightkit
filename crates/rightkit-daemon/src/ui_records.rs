//! What a supervisor reads for its [`UiHost`](crate::ui_supervisor::UiHost): where the UI
//! executable is, the heartbeat and switches in the state files, and a stalled engine phase.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::ui_supervisor::Heartbeat;

/// The first `exe_name` that is a file beside this executable, in one of `subfolders` beside it,
/// or in `installed`.
pub fn find_ui(exe_name: &str, subfolders: &[&str], installed: Option<PathBuf>) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let mut candidates = vec![dir.join(exe_name)];
    candidates.extend(subfolders.iter().map(|sub| dir.join(sub).join(exe_name)));
    candidates.extend(installed.map(|folder| folder.join(exe_name)));
    candidates.into_iter().find(|path| path.is_file())
}

/// The JSON record at `path`, at most `max_bytes` long, with or without a UTF-8 BOM; `read`
/// hears the size read.
pub fn read_record(path: &Path, max_bytes: usize, read: impl FnOnce(u64)) -> Option<Value> {
    let size = std::fs::metadata(path).ok()?.len();
    if size > u64::try_from(max_bytes).unwrap_or(u64::MAX) {
        read(size);
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    read(bytes.len() as u64);
    if bytes.len() > max_bytes {
        return None;
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    serde_json::from_slice(bytes).ok()
}

/// The heartbeat of a relay record: `ts` in Unix milliseconds and the writer's `pid`.
pub fn heartbeat(record: &Value) -> Option<Heartbeat> {
    let number = |name: &str| record.get(name).and_then(Value::as_f64);
    Some(Heartbeat {
        at_ms: number("ts")? as u64,
        pid: number("pid").map(|pid| pid as u32),
    })
}

/// False only when the record says `false` at `pointer`.
pub fn not_switched_off(record: Option<&Value>, pointer: &str) -> bool {
    record.and_then(|record| record.pointer(pointer).and_then(Value::as_bool)) != Some(false)
}

/// A resident record whose phase is `stalled`, noted at most once per interval.
pub struct StallNotes {
    every: Duration,
    last: AtomicU64,
}

impl StallNotes {
    pub const fn new(every: Duration) -> Self {
        Self {
            every,
            last: AtomicU64::new(0),
        }
    }

    /// When a note is due: the whole seconds stalled and the method, each empty when the record
    /// does not say.
    pub fn due(&self, record: &Value) -> Option<(String, String)> {
        let state = record.get("state")?;
        if state.get("phase").and_then(Value::as_str)? != "stalled" {
            return None;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        let last = self.last.load(Ordering::Relaxed);
        if now.saturating_sub(last) < self.every.as_millis() as u64 {
            return None;
        }
        self.last.store(now, Ordering::Relaxed);
        let method = state
            .get("stalledMethod")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let seconds = state
            .get("stalledMs")
            .and_then(Value::as_f64)
            .map(|ms| ((ms / 1000.0) as u64).to_string())
            .unwrap_or_default();
        Some((seconds, method))
    }
}
