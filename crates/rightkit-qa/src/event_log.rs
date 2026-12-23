//! Reads a running app's append-only event log from a byte offset, and waits for lines in it. The
//! path and the line words come from the caller.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::live_app::wait_until;

/// The text after `offset`; the whole file when it is now shorter (rotated), empty when missing.
pub fn since(path: &Path, offset: u64) -> Result<String, String> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(format!("open {}: {error}", path.display())),
    };
    let len = file
        .metadata()
        .map_err(|error| format!("stat {}: {error}", path.display()))?
        .len();
    let from = if len < offset { 0 } else { offset };
    file.seek(SeekFrom::Start(from))
        .map_err(|error| format!("seek {}: {error}", path.display()))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| format!("read {}: {error}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// [`since`], panicking on a read error.
pub fn read_since(path: &Path, offset: u64) -> String {
    let log = since(path, offset);
    assert!(log.is_ok(), "{}: {log:?}", path.display());
    log.unwrap_or_default()
}

/// The current length, 0 when missing; panics on any other error.
pub fn len(path: &Path) -> u64 {
    let meta = std::fs::metadata(path);
    let readable = match &meta {
        Ok(_) => true,
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    };
    assert!(readable, "stat {}: {meta:?}", path.display());
    meta.map(|meta| meta.len()).unwrap_or(0)
}

/// The lines of `log` that are JSON, in order.
pub fn events(log: &str) -> impl DoubleEndedIterator<Item = Value> + '_ {
    log.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
}

/// The lines of `log` that contain `needle`, joined for a failure message.
pub fn lines_with(log: &str, needle: &str) -> String {
    log.lines()
        .filter(|line| line.contains(needle))
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Waits until the text after `offset` holds any of `needles` and returns it; panics with `what`.
pub fn wait_for_any(
    path: &Path,
    what: &str,
    timeout: Duration,
    offset: u64,
    needles: &[&str],
) -> String {
    wait_until(what, timeout, || {
        let log = since(path, offset)?;
        Ok(needles
            .iter()
            .any(|needle| log.contains(needle))
            .then_some(log))
    })
}
