//! Reading a run's tool-call audit: JSON lines with `task`, `seq`, `phase` (`begin`, `end`),
//! `tool`, `effect` and `code`. `files` are given oldest first.

use std::path::Path;

use serde_json::{json, Value};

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
