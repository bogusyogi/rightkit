//! What a supervisor writes about itself: a state record other processes read, and the marker a
//! requested stop leaves so the supervisor can tell it from a crash. The host names both files.

use std::io::Write as _;
use std::path::Path;

use serde_json::{json, Value};

const RECORD_VERSION: u64 = 1;
const RECORD_EVERY_MS: u64 = 5_000;
const RESTART_WINDOW_MS: u64 = 60_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastFailure {
    pub reason: String,
    pub streak: u32,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupervisorRecord {
    pub state: &'static str,
    pub engine_pid: u32,
    pub launches: u32,
    pub started_ms: Option<u64>,
    /// Exit code and when.
    pub last_exit: Option<(Option<i32>, u64)>,
    pub last_failure: Option<LastFailure>,
    pub restart_delay_ms: Option<u64>,
    /// When each recent restart happened.
    pub restarts: Vec<u64>,
    written_ms: u64,
}

impl Default for SupervisorRecord {
    fn default() -> Self {
        Self::new()
    }
}

impl SupervisorRecord {
    pub const fn new() -> Self {
        SupervisorRecord {
            state: "starting",
            engine_pid: 0,
            launches: 0,
            started_ms: None,
            last_exit: None,
            last_failure: None,
            restart_delay_ms: None,
            restarts: Vec::new(),
            written_ms: 0,
        }
    }

    /// The body to write now, or `None` when one was written too recently and `force` is false.
    pub fn publish(&mut self, now_ms: u64, force: bool) -> Option<String> {
        if !force && now_ms.saturating_sub(self.written_ms) < RECORD_EVERY_MS {
            return None;
        }
        self.written_ms = now_ms;
        self.restarts
            .retain(|at| now_ms.saturating_sub(*at) <= RESTART_WINDOW_MS);
        let last_exit: Option<Value> = self
            .last_exit
            .map(|(code, at)| json!({ "code": code, "atMs": at }));
        let last_failure: Option<Value> = self.last_failure.as_ref().map(|f| {
            json!({
                "reason": f.reason, "streak": f.streak, "atMs": f.at_ms,
            })
        });
        Some(
            json!({
                "version": RECORD_VERSION,
                "pid": std::process::id(),
                "updatedMs": now_ms,
                "state": self.state,
                "enginePid": self.engine_pid,
                "launches": self.launches,
                "startedMs": self.started_ms,
                "restartsInWindow": self.restarts.len(),
                "restartDelayMs": self.restart_delay_ms,
                "lastExit": last_exit,
                "lastProbeFailure": last_failure,
            })
            .to_string(),
        )
    }
}

/// Replaces `path` with `body` without waiting for the disk.
pub fn write_state(path: &Path, body: &str) -> rightkit_fs::Result<()> {
    let options = rightkit_fs::AtomicOptions {
        durable: false,
        ..Default::default()
    };
    rightkit_fs::atomic_write_with(path, options, |file| file.write_all(body.as_bytes()))
}

/// Records that `app` asked for a stop at `now_ms`.
pub fn write_stop_marker(path: &Path, app: &str, now_ms: u64) -> rightkit_fs::Result<()> {
    let body = json!({
        "version": 1,
        "pid": std::process::id(),
        "requestedMs": now_ms,
        "app": app,
    })
    .to_string();
    write_state(path, &body)
}

/// True when the marker at `path` records a stop asked for at or after `since_ms`.
pub fn stop_requested_since(path: &Path, since_ms: u64) -> bool {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value["requestedMs"].as_u64())
        .is_some_and(|at| at >= since_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishing_is_throttled_and_forgets_old_restarts() {
        let mut record = SupervisorRecord::new();
        record.restarts = vec![1_000, 90_000];
        let body = record.publish(100_000, false).expect("first write");
        let value: Value = serde_json::from_str(&body).expect("json");
        assert_eq!(value["restartsInWindow"], 1);
        assert_eq!(value["state"], "starting");
        assert!(record.publish(101_000, false).is_none());
        assert!(record.publish(101_000, true).is_some());
    }

    #[test]
    fn a_stop_marker_counts_only_from_its_time_on() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("stop.json");
        assert!(!stop_requested_since(&path, 0));
        write_stop_marker(&path, "host", 500).expect("write");
        assert!(stop_requested_since(&path, 500));
        assert!(!stop_requested_since(&path, 501));
    }
}
