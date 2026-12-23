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
