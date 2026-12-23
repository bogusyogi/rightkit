//! Small state files a resident writes and a command-line program reads.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

fn saved(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn since_epoch() -> Option<Duration> {
    SystemTime::now().duration_since(UNIX_EPOCH).ok()
}

/// The record at `path` when its `state` is `healthy` or `unhealthy` and its `updated`
/// (seconds) is at most `fresh_secs` old.
pub fn fresh_state(path: &Path, fresh_secs: i64) -> Option<Value> {
    let saved = saved(path)?;
    saved["state"]
        .as_str()
        .filter(|s| matches!(*s, "healthy" | "unhealthy"))?;
    let now = i64::try_from(since_epoch()?.as_secs()).ok()?;
    (now.saturating_sub(saved["updated"].as_i64()?) <= fresh_secs).then_some(saved)
}

/// The last entry of the record's `recent` list when its `modifiedMs` is at most `max_age_ms` old.
pub fn last_recent(path: &Path, max_age_ms: i64) -> Option<Value> {
    let last = saved(path)?["recent"].as_array()?.last()?.clone();
    let now = i64::try_from(since_epoch()?.as_millis()).ok()?;
    (now.saturating_sub(last["modifiedMs"].as_i64()?) <= max_age_ms).then_some(last)
}

/// A service the resident at `record` says it runs: its state and its process when that is still
/// alive. `None` when the resident that wrote the record is gone.
pub fn resident_service(
    record: &Path,
    service: &str,
    alive: impl Fn(u32) -> bool,
) -> Option<Value> {
    let saved = saved(record)?;
    if !alive(u32::try_from(saved["pid"].as_u64()?).ok()?) {
        return None;
    }
    let state = saved["state"][service].as_str()?;
    let pid = saved["state"][format!("{service}Pid")]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid != 0 && alive(*pid));
    Some(serde_json::json!({"state": state, "pid": pid}))
}

/// The fields of a saved health record a caller reports: its state, reasons, details and start,
/// with the fields named in `more`.
pub fn health_summary(saved: &Value, more: &[&str]) -> Value {
    let list = |key: &str| saved[key].as_array().cloned().unwrap_or_default();
    let mut out = serde_json::json!({
        "state": saved["state"],
        "reasons": list("reasons"),
        "details": list("details"),
        "since": saved["since"].as_i64(),
    });
    for key in more {
        out[*key] = saved[*key].clone();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_or_unknown_state_is_not_reported() {
        let path = std::env::temp_dir().join(format!("rk-health-{}.json", std::process::id()));
        let now = since_epoch().unwrap().as_secs();
        std::fs::write(&path, format!(r#"{{"state":"healthy","updated":{now}}}"#)).unwrap();
        assert!(fresh_state(&path, 60).is_some());
        std::fs::write(&path, r#"{"state":"healthy","updated":1}"#).unwrap();
        assert!(fresh_state(&path, 60).is_none());
        std::fs::write(&path, format!(r#"{{"state":"odd","updated":{now}}}"#)).unwrap();
        assert!(fresh_state(&path, 60).is_none());
        std::fs::remove_file(&path).unwrap();
    }
}

/// A service the resident at `record` says it runs: its state and its process when that is still
/// alive. `None` when the resident that wrote the record is gone.
pub fn resident_service(
    record: &Path,
    service: &str,
    alive: impl Fn(u32) -> bool,
) -> Option<Value> {
    let saved = saved(record)?;
    if !alive(u32::try_from(saved["pid"].as_u64()?).ok()?) {
        return None;
    }
    let state = saved["state"][service].as_str()?;
    let pid = saved["state"][format!("{service}Pid")]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid != 0 && alive(*pid));
    Some(serde_json::json!({"state": state, "pid": pid}))
}

/// The fields of a saved health record a caller reports: its state, reasons, details and start,
/// with the fields named in `more`.
pub fn health_summary(saved: &Value, more: &[&str]) -> Value {
    let list = |key: &str| saved[key].as_array().cloned().unwrap_or_default();
    let mut out = serde_json::json!({
        "state": saved["state"],
        "reasons": list("reasons"),
        "details": list("details"),
        "since": saved["since"].as_i64(),
    });
    for key in more {
        out[*key] = saved[*key].clone();
    }
    out
}
