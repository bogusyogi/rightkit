//! Reading a run's tool-call audit: JSON lines with `task`, `seq`, `phase` (`begin`, `end`),
//! `tool`, `effect` and `code`. `files` are given oldest first.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// The audit at `path` and the file it rotated into, oldest first.
pub fn audit_files(path: &Path) -> [PathBuf; 2] {
    let mut rotated = path.file_name().unwrap_or_default().to_os_string();
    rotated.push(".1");
    [path.with_file_name(rotated), path.to_path_buf()]
}

/// Appends one owner-only audit line, stamped with its format version and the time, rotating
/// past `max_bytes`.
#[cfg(feature = "tool-broker")]
pub fn append_audit(path: PathBuf, max_bytes: u64, record: &Value) -> std::io::Result<()> {
    let store = rightkit_logs::JsonlStore::new(path, max_bytes).with_owner_only(true);
    let mut record = record.clone();
    if let Value::Object(map) = &mut record {
        map.insert("v".into(), json!(1));
        map.insert("at_ms".into(), json!(crate::now_ms()));
    }
    store.append_value(&record)
}

/// Whether the audit proves that no call of `task_id` changed anything: every call begun as an
/// effect ended with one of `no_effect_codes` or as not an effect. A file that exists and cannot be
/// read, or a line that is not JSON, proves nothing.
pub fn shows_no_effect(files: &[&Path], task_id: &str, no_effect_codes: &[&str]) -> bool {
    let mut lines: Vec<String> = Vec::new();
    for file in files {
        match std::fs::read_to_string(file) {
            Ok(text) => lines.extend(text.lines().map(str::to_string)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    let mut begun: Vec<(u64, bool)> = Vec::new();
    for line in &lines {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            return false;
        };
        if record["task"].as_str() != Some(task_id) {
            continue;
        }
        let seq = record["seq"].as_u64().unwrap_or(0);
        match record["phase"].as_str() {
            Some("begin") if record["effect"].as_bool() != Some(false) => begun.push((seq, false)),
            Some("end") => {
                let clean = record["code"]
                    .as_str()
                    .is_some_and(|c| no_effect_codes.contains(&c))
                    || record["effect"].as_bool() == Some(false);
                if let Some(entry) = begun.iter_mut().find(|(s, _)| *s == seq) {
                    entry.1 = clean;
                }
            }
            _ => {}
        }
    }
    begun.iter().all(|(_, clean)| *clean)
}

/// Whether every receipt file can be read and every line parses; a missing file proves nothing lost.
pub fn receipts_readable(files: &[&Path]) -> bool {
    files
        .iter()
        .all(|file| match std::fs::read_to_string(file) {
            Ok(text) => text
                .lines()
                .all(|line| serde_json::from_str::<Value>(line).is_ok()),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        })
}

/// `{"tool", "outcome"}` of every call of `task_id` that ended.
pub fn finished_calls(files: &[&Path], task_id: &str) -> Vec<Value> {
    files
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .flat_map(|text| text.lines().map(str::to_string).collect::<Vec<_>>())
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .filter(|record| record["task"] == task_id && record["phase"] == "end")
        .map(|record| json!({"tool": record["tool"], "outcome": record["code"]}))
        .collect()
}
