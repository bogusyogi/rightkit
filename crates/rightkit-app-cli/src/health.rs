//! Small state files a resident writes and a command-line program reads.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::report::strings;

fn saved(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

pub(crate) fn since_epoch() -> Option<Duration> {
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

/// How a reported health record reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Healthy, with what it watches switched off (`mode` is `disabled`).
    Off,
    Healthy,
    /// Any other state, with the record's `reasons` and then its `details`.
    Unhealthy(Vec<String>),
    /// The record has no state.
    Unreported,
}

/// The standing of `record`; its words come escaped for a terminal.
pub fn standing(record: &Value) -> Standing {
    match record["state"].as_str() {
        Some("healthy") if record["mode"].as_str() == Some("disabled") => Standing::Off,
        Some("healthy") => Standing::Healthy,
        Some(_) => {
            let mut reasons = strings(&record["reasons"]);
            reasons.extend(strings(&record["details"]));
            Standing::Unhealthy(reasons)
        }
        None => Standing::Unreported,
    }
}

/// What a record that is not healthy gives as its cause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The record's `details`, when it has any.
    Details(Vec<String>),
    /// Otherwise its `reasons`, which may be none.
    Reasons(Vec<String>),
}

/// How a health record whose `details` stand in for its `reasons` reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CauseStanding {
    Healthy,
    Unhealthy(Cause),
    /// The record has no state.
    Unreported,
}

/// The standing of `record` with one cause to say; its words come escaped for a terminal. Unlike
/// [`standing`], `mode` is not read and `details` replace `reasons`.
pub fn cause_standing(record: &Value) -> CauseStanding {
    match record["state"].as_str() {
        Some("healthy") => CauseStanding::Healthy,
        Some(_) => {
            let details = strings(&record["details"]);
            CauseStanding::Unhealthy(if details.is_empty() {
                Cause::Reasons(strings(&record["reasons"]))
            } else {
                Cause::Details(details)
            })
        }
        None => CauseStanding::Unreported,
    }
}

/// How one health record of the status answer is read from the state folder.
pub enum HealthRead<'a> {
    /// [`fresh_state`] of `file`, cut to [`health_summary`] with `more`.
    Fresh {
        file: &'a str,
        fresh_secs: i64,
        more: &'a [&'a str],
    },
    /// The `keys` of [`last_recent`] in `file`.
    Recent {
        file: &'a str,
        max_age_ms: i64,
        keys: &'a [&'a str],
    },
    /// [`resident_service`] in `file`.
    Resident {
        file: &'a str,
        service: &'a str,
        alive: &'a dyn Fn(u32) -> bool,
    },
    /// The trimmed, non-empty text at `key` of the record `read` returns.
    Text {
        read: &'a dyn Fn(&Path) -> Option<Value>,
        key: &'a str,
    },
    /// A record the app reads itself.
    With(&'a dyn Fn(&Path) -> Option<Value>),
}

/// One field of the status answer.
pub struct HealthSource<'a> {
    pub field: &'a str,
    pub read: HealthRead<'a>,
    /// Written when nothing is there; without it the field is left out.
    pub missing: Option<Value>,
}

fn read_source(dir: &Path, read: &HealthRead<'_>) -> Option<Value> {
    match read {
        HealthRead::Fresh {
            file,
            fresh_secs,
            more,
        } => Some(health_summary(
            &fresh_state(&dir.join(file), *fresh_secs)?,
            more,
        )),
        HealthRead::Recent {
            file,
            max_age_ms,
            keys,
        } => {
            let last = last_recent(&dir.join(file), *max_age_ms)?;
            let mut out = serde_json::json!({});
            for key in *keys {
                out[*key] = last[*key].clone();
            }
            Some(out)
        }
        HealthRead::Resident {
            file,
            service,
            alive,
        } => resident_service(&dir.join(file), service, alive),
        HealthRead::Text { read, key } => read(dir)?[*key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(Value::from),
        HealthRead::With(read) => read(dir),
    }
}

/// Adds to `value`, in order, what each source finds in `dir`.
pub fn add_health(value: &mut Value, dir: Option<&Path>, sources: &[HealthSource<'_>]) {
    for source in sources {
        let found = dir.and_then(|dir| read_source(dir, &source.read));
        if let Some(found) = found.or_else(|| source.missing.clone()) {
            value[source.field] = found;
        }
    }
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

    #[test]
    fn a_healthy_record_switched_off_reads_as_off() {
        let off = serde_json::json!({"state": "healthy", "mode": "disabled"});
        assert_eq!(standing(&off), Standing::Off);
        let bad = serde_json::json!({"state": "unhealthy", "reasons": ["a"], "details": ["b"]});
        assert_eq!(
            standing(&bad),
            Standing::Unhealthy(vec!["a".into(), "b".into()])
        );
        assert_eq!(standing(&Value::Null), Standing::Unreported);
    }

    #[test]
    fn details_replace_reasons_as_the_cause() {
        let both =
            serde_json::json!({"state": "degraded", "reasons": ["a"], "details": ["b", "c"]});
        assert_eq!(
            cause_standing(&both),
            CauseStanding::Unhealthy(Cause::Details(vec!["b".into(), "c".into()]))
        );
        let reasons = serde_json::json!({"state": "unhealthy", "reasons": ["a"], "details": []});
        assert_eq!(
            cause_standing(&reasons),
            CauseStanding::Unhealthy(Cause::Reasons(vec!["a".into()]))
        );
        let neither = serde_json::json!({"state": "unhealthy"});
        assert_eq!(
            cause_standing(&neither),
            CauseStanding::Unhealthy(Cause::Reasons(Vec::new()))
        );
        let off = serde_json::json!({"state": "healthy", "mode": "disabled"});
        assert_eq!(cause_standing(&off), CauseStanding::Healthy);
        assert_eq!(cause_standing(&Value::Null), CauseStanding::Unreported);
    }
}
