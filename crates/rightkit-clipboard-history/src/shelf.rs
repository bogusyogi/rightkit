//! The received-files shelf that outlives its card: up to `MAX_ITEMS` newest received files kept
//! in `nearby-shelf.json` in the host data folder (the Mac's `nearby-shelf.json`): path, sender
//! device name, received-at in unix milliseconds. Reading tolerates a missing or damaged file;
//! entries whose file is gone are dropped; every write is atomic. It never moves, deletes or runs
//! a file.

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const FILE: &str = "nearby-shelf.json";
const MAX_ITEMS: usize = 20;
const MAX_BYTES: usize = 1024 * 1024;
/// Keep up to 64 KiB at a UTF-8 boundary and mark partial copies.
const TEXT_CAP: usize = 64 * 1024;

static GUARD: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    pub sender: String,
    /// Unix milliseconds.
    pub at_ms: u64,
    /// A received message (#467): its text, with an empty `path`.
    pub text: Option<String>,
}

fn json_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The file's bytes, or `None` when it is missing or larger than the reader accepts. The size is
/// checked first, so an oversized file is not read at all.
fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES as u64 {
        return None;
    }
    std::fs::read(path).ok()
}

fn read() -> Vec<Entry> {
    let Some(dir) = crate::host::data_dir() else {
        return Vec::new();
    };
    let Some(bytes) = read_bounded(&dir.join(FILE)) else {
        return Vec::new();
    };
    let Some(root) = crate::json::parse(&bytes, MAX_BYTES) else {
        return Vec::new();
    };
    let list = root.get("items").and_then(|v| v.as_array());
    let mut out: Vec<Entry> = Vec::new();
    for item in list.unwrap_or_default() {
        let text = item
            .get("text")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let (Some(path), Some(sender), Some(at)) = (
            item.get("path").and_then(|v| v.as_str()),
            item.get("sender").and_then(|v| v.as_str()),
            item.get("at")
                .and_then(|v| v.as_f64())
                .filter(|n| *n >= 0.0),
        ) else {
            continue;
        };
        let entry = Entry {
            path: path.to_string(),
            sender: sender.to_string(),
            at_ms: at as u64,
            text,
        };
        let fresh = if entry.text.is_some() {
            entry.path.is_empty() && !out.iter().any(|e| e.text == entry.text)
        } else {
            Path::new(&entry.path).is_absolute()
                && !entry.path.chars().any(|c| c.is_control())
                && !out.iter().any(|e| e.path == entry.path)
        };
        if fresh {
            out.push(entry);
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.at_ms));
    out.truncate(MAX_ITEMS);
    out
}

/// Saves the shelf; `false` when it was not written.
fn write(items: &mut Vec<Entry>) -> bool {
    let Some(dir) = crate::host::data_dir() else {
        return false;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    // Count escaped JSON bytes, including separators and the closing suffix. A full
    // shelf of messages can exceed the reader's limit before reaching MAX_ITEMS.
    let mut body = String::from("{\"items\":[");
    let mut kept = 0;
    for e in items.iter() {
        let text = e
            .text
            .as_ref()
            .map(|t| format!(",\"text\":{}", json_text(t)))
            .unwrap_or_default();
        let separator = if kept == 0 { "" } else { "," };
        let row = format!(
            "{separator}{{\"path\":{},\"sender\":{},\"at\":{}{text}}}",
            json_text(&e.path),
            json_text(&e.sender),
            e.at_ms,
        );
        if body.len() + row.len() + 2 > MAX_BYTES {
            break;
        }
        body.push_str(&row);
        kept += 1;
    }
    items.truncate(kept);
    body.push_str("]}");
    rightkit_fs::atomic_write(&dir.join(FILE), body.as_bytes()).is_ok()
}

fn alive(items: Vec<Entry>) -> Vec<Entry> {
    items
        .into_iter()
        .filter(|e| e.text.is_some() || Path::new(&e.path).is_file())
        .collect()
}

/// The shelf, newest first, without entries whose file is gone (the file is rewritten when any
/// were dropped). The Send card's idle device list reads it.
pub fn list() -> Vec<Entry> {
    let _lock = GUARD.lock().unwrap_or_else(|p| p.into_inner());
    let stored = read();
    let mut kept = alive(stored.clone());
    if kept.len() != stored.len() {
        write(&mut kept);
    }
    kept
}

/// Adds files received from `sender` now, newest first, and returns the shelf.
pub fn record(files: &[String], sender: &str) -> Vec<Entry> {
    let _lock = GUARD.lock().unwrap_or_else(|p| p.into_inner());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let mut items: Vec<Entry> = files
        .iter()
        .filter(|p| Path::new(p.as_str()).is_absolute() && Path::new(p.as_str()).is_file())
        .map(|p| Entry {
            path: p.clone(),
            sender: sender.to_string(),
            at_ms: now,
            text: None,
        })
        .collect();
    for old in read() {
        if !items.iter().any(|e| e.path == old.path) {
            items.push(old);
        }
    }
    let mut kept = alive(items);
    kept.truncate(MAX_ITEMS);
    if write(&mut kept) {
        kept
    } else {
        // Not saved: the shelf as it is on disk, without the new files.
        read()
    }
}

/// Adds a message from `sender` now, newest first. A click copies the stored message,
/// including a visible marker whenever its UTF-8 payload exceeded 64 KiB.
pub fn record_text(text: &str, sender: &str) {
    if text.trim().is_empty() {
        return;
    }
    let _lock = GUARD.lock().unwrap_or_else(|p| p.into_inner());
    let mut payload = text[..text.floor_char_boundary(TEXT_CAP)].to_owned();
    if text.len() > TEXT_CAP {
        payload.push_str("\n… (truncated)");
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let mut items = vec![Entry {
        path: String::new(),
        sender: sender.to_string(),
        at_ms: now,
        text: Some(payload),
    }];
    for old in read() {
        if old.text.is_none() || old.text != items[0].text {
            items.push(old);
        }
    }
    let mut kept = alive(items);
    kept.truncate(MAX_ITEMS);
    if !write(&mut kept) {
        crate::host::log_info("clipboard", &[("result", "shelf_not_saved")]);
    }
}

/// The newest received files as rows of path and detail, at most `limit`, texts left out.
/// `name` words the file, `from` its sender and `ago` the Unix time it arrived.
pub fn file_rows(
    entries: Vec<Entry>,
    limit: usize,
    name: impl Fn(&str) -> String,
    from: impl Fn(&str) -> String,
    ago: impl Fn(u64) -> String,
) -> Vec<(String, String)> {
    entries
        .into_iter()
        .filter(|e| e.text.is_none())
        .take(limit)
        .map(|e| {
            let mut detail = name(&e.path);
            if !e.sender.is_empty() {
                detail.push_str(&format!("  \u{b7}  {}", from(&e.sender)));
            }
            if e.at_ms > 0 {
                detail.push_str(&format!("  \u{b7}  {}", ago(e.at_ms / 1000)));
            }
            (e.path, detail)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_oversized_shelf_file_is_not_read() {
        let dir = std::env::temp_dir().join(format!("rk-shelf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        std::fs::write(&path, vec![b' '; MAX_BYTES + 1]).unwrap();
        let oversized = read_bounded(&path);
        std::fs::write(&path, b"{\"items\":[]}").unwrap();
        let small = read_bounded(&path);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(oversized.is_none());
        assert_eq!(small.as_deref(), Some(&b"{\"items\":[]}"[..]));
    }
}
