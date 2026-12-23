// `RuntimeHealthSnapshot` and the per-subsystem health structs. The contract
// is stable so Settings → Diagnostics and hang diagnostics can read it without
// frontend churn as ownership changes.
//
// Subsystems that have not been cut over report `unwired` with a `reason`.
// Subsystems that exist but are idle report `idle`. We never return a
// fabricated "phase 1 not wired" string.

use serde::Serialize;
use std::collections::BTreeMap;

use crate::runtime::service::ServicePhase;

/// Per-service health. Returned by `RuntimeService::health_snapshot`.
#[derive(Debug, Clone, Serialize)]
pub struct ServiceHealth {
    pub name: &'static str,
    pub phase: &'static str,
    pub last_success_ms: Option<i64>,
    pub last_error_ms: Option<i64>,
    pub last_error: Option<String>,
    /// Free-form key/value timing summary. Use small numeric types so the
    /// JSON shape stays compact. Keys are operation names (`"apply"`,
    /// `"fetch"`, `"lease"`, …); values are milliseconds observed.
    pub timings: BTreeMap<&'static str, TimingStat>,
}

impl ServiceHealth {
    /// Build a stub health record for a service that has not been cut over
    /// yet. The shape matches what a real impl would return so the frontend
    /// can render rows uniformly.
    pub fn stub(name: &'static str) -> Self {
        Self {
            name,
            phase: ServicePhase::Unwired.as_str(),
            last_success_ms: None,
            last_error_ms: None,
            last_error: None,
            timings: BTreeMap::new(),
        }
    }
}

/// Running summary of observed operation durations.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct TimingStat {
    pub count: u64,
    pub last_ms: u128,
    pub max_ms: u128,
}

impl TimingStat {
    pub fn record(&mut self, ms: u128) {
        self.count = self.count.saturating_add(1);
        self.last_ms = ms;
        if ms > self.max_ms {
            self.max_ms = ms;
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DbHealth {
    pub status: SubsystemStatus,
    pub reason: Option<String>,
    /// Path the DB is open at, or would be open at. Always populated.
    pub db_path: String,
    /// True if a reader companion connection is also open. UI hot paths
    /// (list / search / thread) use this; false means they fall back to the
    /// writer connection.
    pub reader_available: bool,
    /// Last `PRAGMA wal_checkpoint(TRUNCATE)` observed by the repo. None
    /// when the runtime has not cut over.
    pub last_checkpoint_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncHealth {
    pub status: SubsystemStatus,
    pub reason: Option<String>,
    /// Current poll cadence mode. `Focused`, `Burst`, or `Unwired`.
    pub cadence_mode: &'static str,
    /// The owner recorded in `sync_state.lease_owner`, if any.
    pub current_lease_owner: Option<String>,
    /// Age of the current lease in milliseconds, or None if no lease held.
    pub lease_age_ms: Option<i64>,
    /// Per-account error from `set_account_error`. None if the last pass
    /// succeeded. Surfaced so the UI can show "Gmail sync paused for X" in
    /// the account switcher without polling.
    pub last_account_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutboxHealth {
    pub status: SubsystemStatus,
    pub reason: Option<String>,
    /// Live outbox rows of any status, as `list_outbox` returns them: capped
    /// at 100, so 100 means "100 or more".
    pub pending: i64,
    /// Subset with `status = 'queued'` awaiting first send.
    pub queued: i64,
    /// Subset with `status = 'failed'` and `attempts < MAX_SEND_ATTEMPTS`.
    pub retryable_failed: i64,
    /// Subset with `status = 'failed'` and `attempts >= MAX_SEND_ATTEMPTS`
    /// — manual resend required.
    pub stuck: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebviewHealth {
    pub status: SubsystemStatus,
    pub reason: Option<String>,
    pub hidden: bool,
    pub suspended: bool,
    /// Number of times the idle machine has suspended the WebView since
    /// startup. A hide shorter than the suspend delay is not counted.
    pub hide_show_cycles: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct OauthHealth {
    pub status: SubsystemStatus,
    pub reason: Option<String>,
    pub flow_active: bool,
    /// Wall-clock ms when the active flow started, if any. None when no
    /// flow is in flight.
    pub started_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SubsystemStatus {
    /// Subsystem is running and reporting.
    Running,
    /// Subsystem exists but is in an idle / unstarted phase.
    Idle,
    /// Subsystem is not currently owned by a runtime service. `reason` should
    /// explain where the live state still lives.
    Unwired,
}

/// Top-level snapshot returned by the shell's `runtime_health` command.
#[derive(Debug, Clone, Serialize)]
pub struct RuntimeHealthSnapshot {
    /// Wall-clock ms when this snapshot was assembled. Useful for staleness
    /// detection in the UI.
    pub captured_at_ms: i64,
    pub db: DbHealth,
    pub sync: SyncHealth,
    pub outbox: OutboxHealth,
    pub webview: WebviewHealth,
    pub oauth: OauthHealth,
    /// Per-service health. One entry per `RuntimeService` registered with
    /// the host. Order is registration order.
    pub services: Vec<ServiceHealth>,
    /// Reserved for per-operation aggregates. Currently always empty: repo
    /// timings go to the perf diag log only.
    pub timings: BTreeMap<&'static str, TimingStat>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_stat_records_count_and_max() {
        let mut t = TimingStat::default();
        t.record(10);
        t.record(40);
        t.record(20);
        assert_eq!(t.count, 3);
        assert_eq!(t.max_ms, 40);
        assert_eq!(t.last_ms, 20);
    }

    #[test]
    fn subsystem_status_strings_are_stable_for_frontend() {
        for (status, text) in [
            (SubsystemStatus::Running, "running"),
            (SubsystemStatus::Idle, "idle"),
            (SubsystemStatus::Unwired, "unwired"),
        ] {
            assert_eq!(serde_json::to_value(status).unwrap(), text);
        }
    }
}
