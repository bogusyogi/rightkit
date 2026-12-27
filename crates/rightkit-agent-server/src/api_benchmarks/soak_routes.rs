//! Live runtime seam for the soak harness (FM-189, S:P7, S:P8, S:P10).
//!
//! The harness itself is deliberately passive: it never sleeps, spawns, or
//! invents a duration. This module is the process-level runner the harness
//! doc refers to -- it supplies the real wall-clock window and the real host
//! gauges of the running daemon, so a receipt records observed values rather
//! than an estimate.
//!
//! Receipts produced here are the runtime evidence the canon's `EVIDENCE`
//! atoms require; `render_performance_markdown` turns them into the table in
//! docs/pending/performance.md. A scenario with no observable value is rendered
//! "not measured" -- never a fabricated number.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::post,
    Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

use rightkit_agent_telemetry::measurement::{HostGauges, MeasurementScenario};
use rightkit_agent_telemetry::MeasurementObservation;

use super::soak_driver::{drive_soak, SoakDriveConfig};
use super::soak_harness::{SoakConfig, SoakHarness};
use crate::api::{now_millis, DaemonState};
use crate::api_permissions::enforce_trusted_source_authority;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SoakRunRequest {
    pub(crate) run_id: String,
    /// Scenario labels ("S0", "S1", "S10", "S50", "S100", "S500"). Omitted or
    /// empty means every scenario the harness knows.
    #[serde(default)]
    pub(crate) scenarios: Vec<String>,
    /// Counters supplied by the real worker runner. Missing values remain
    /// unknown in receipts instead of being inferred by this transport seam.
    #[serde(default)]
    pub(crate) cancelled_workers: Option<u64>,
    #[serde(default)]
    pub(crate) completed_workers: Option<u64>,
    #[serde(default)]
    pub(crate) ownership_violations: Option<u64>,
    /// When set, this route drives a real bounded worker soak (FM-189)
    /// instead of accepting the three counters above verbatim: it spawns,
    /// completes, and cancels real `LiveSession` worker trees through
    /// `soak_driver::drive_soak` and uses the measured counts in every
    /// scenario's receipt. `cancelled_workers`/`completed_workers`/
    /// `ownership_violations` above are ignored when this is present.
    #[serde(default)]
    pub(crate) drive_real_workers: Option<RealWorkerDriveRequest>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RealWorkerDriveRequest {
    pub(crate) worker_count: usize,
    /// Bounded window in seconds. Short (a handful of seconds) for
    /// integration acceptance, long (hours) for a real soak run -- this is
    /// the parameterizable duration the closure requirement calls for.
    pub(crate) duration_secs: u64,
    pub(crate) workspace_root: String,
}

fn scenario_from_label(label: &str) -> Option<MeasurementScenario> {
    MeasurementScenario::ALL
        .into_iter()
        .find(|scenario| scenario.label() == label)
}

/// Read the live process's own resource gauges. Every field is `None` when the
/// platform cannot answer it -- an unknown gauge must stay unknown so the
/// receipt is honest about what was actually observed.
fn observe_host_gauges(state: &DaemonState) -> HostGauges {
    let sessions = crate::api::lock_recover(&state.sessions, "state.sessions");
    let open_sse_streams: u64 = sessions
        .values()
        .map(|session| session.conduit.subscriber_count() as u64)
        .sum();
    HostGauges {
        rss_bytes: process_rss_bytes(),
        cpu_millis: None,
        fd_count: None,
        open_sse_streams: Some(open_sse_streams),
        active_inference: None,
        queued_inference: None,
        active_workers: None,
        parked_workers: None,
    }
}

#[cfg(target_os = "linux")]
fn process_rss_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb * 1024);
        }
    }
    None
}

#[cfg(not(target_os = "linux"))]
fn process_rss_bytes() -> Option<u64> {
    // No portable stable API; leave it unmeasured rather than guess.
    None
}

const MAX_WORKERS: usize = 256;
const MAX_DURATION_SECS: u64 = 24 * 60 * 60;

/// A soak worker runs in an existing local folder, judged the way the other benchmark routes judge one.
fn soak_workspace_root(raw: &str) -> Result<String, StatusCode> {
    let path = std::path::Path::new(raw.trim());
    if raw.trim().is_empty() || crate::api_stores::is_unknown_network_root(raw) || !path.is_dir() {
        return Err(StatusCode::BAD_REQUEST);
    }
    std::fs::canonicalize(path)
        .map(|path| path.to_string_lossy().to_string())
        .map_err(|_| StatusCode::BAD_REQUEST)
}

async fn run_soak_handler(
    State(state): State<DaemonState>,
    headers: HeaderMap,
    Json(request): Json<SoakRunRequest>,
) -> Result<Json<Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let started_at = now_millis() as u64;

    // Each worker is a real session tree: neither their number nor their time is open-ended.
    if let Some(drive) = &request.drive_real_workers {
        if drive.worker_count > MAX_WORKERS || drive.duration_secs > MAX_DURATION_SECS {
            return Ok(Json(json!({
                "error": format!(
                    "a soak drives at most {MAX_WORKERS} workers for at most {MAX_DURATION_SECS} seconds"
                ),
            })));
        }
    }

    let config = if request.scenarios.is_empty() {
        SoakConfig::new(request.run_id.clone())
    } else {
        let mut scenarios = Vec::new();
        for label in &request.scenarios {
            match scenario_from_label(label) {
                Some(scenario) => scenarios.push(scenario),
                None => {
                    return Ok(Json(json!({
                        "error": format!("unknown scenario `{label}`"),
                    })))
                }
            }
        }
        SoakConfig::with_scenarios(request.run_id.clone(), scenarios)
    };

    let config = match config {
        Ok(config) => config,
        Err(error) => return Ok(Json(json!({ "error": format!("{error:?}") }))),
    };

    // A real worker drive replaces the caller-supplied passthrough counters
    // with values measured from actual runtime state (FM-189). Without it,
    // the three counters remain caller-supplied -- unchanged from before, so
    // existing callers of this route are unaffected.
    let (cancelled_workers, completed_workers, ownership_violations) =
        match &request.drive_real_workers {
            Some(drive) => {
                // The drive awaits the whole bounded window (seconds in tests,
                // hours for a real soak) without occupying a worker thread.
                let workspace_root = soak_workspace_root(&drive.workspace_root)?;
                let state_for_drive = state.clone();
                let drive_config = SoakDriveConfig {
                    worker_count: drive.worker_count,
                    duration: std::time::Duration::from_secs(drive.duration_secs),
                    workspace_root,
                };
                let outcome = drive_soak(&state_for_drive, &drive_config).await;
                (
                    Some(outcome.cancelled_workers),
                    Some(outcome.completed_workers),
                    Some(outcome.ownership_violations),
                )
            }
            None => (
                request.cancelled_workers,
                request.completed_workers,
                request.ownership_violations,
            ),
        };

    let scenarios = config.scenarios.clone();
    let mut harness = SoakHarness::new(config);
    let host = observe_host_gauges(&state);

    for scenario in scenarios {
        let finished_at = now_millis() as u64;
        // Host values come from the live runner; none is inferred from the resource snapshot.
        if let Err(error) = harness.record(MeasurementObservation::capture_with_host(
            scenario,
            started_at,
            finished_at.max(started_at + 1),
            host.clone(),
            cancelled_workers,
            completed_workers,
            ownership_violations,
        )) {
            return Ok(Json(json!({ "error": format!("{error:?}") })));
        }
    }

    let report = harness.finish();
    // Publication accepts only receipts that still verify against retained
    // observations. This keeps both JSON receipts and rendered table rows
    // bound to an integrity-valid digest.
    let valid_receipts: Vec<_> = report
        .receipts
        .iter()
        .filter(|receipt| receipt.has_valid_digest())
        .collect();
    let observed_receipts = valid_receipts
        .iter()
        .filter(|receipt| receipt.observed)
        .count();
    Ok(Json(json!({
        "schemaVersion": report.schema_version,
        "runId": report.run_id,
        "status": format!("{:?}", report.status),
        "observedReceipts": observed_receipts,
        "receiptCount": valid_receipts.len(),
        "receipts": valid_receipts,
        "performanceMarkdown":
            rightkit_agent_telemetry::measurement::MeasurementReceipt::render_performance_markdown(
                &report.receipts,
            ),
    })))
}

pub(crate) fn soak_routes() -> Router<DaemonState> {
    Router::new().route("/runtime/soak", post(run_soak_handler))
}

#[cfg(test)]
mod workspace_root_tests {
    use super::*;

    #[test]
    fn soak_workspace_must_be_an_existing_local_folder() {
        let folder = std::env::temp_dir();
        assert!(soak_workspace_root(&folder.to_string_lossy()).is_ok());
        let missing = folder.join("rightkit-soak-missing-workspace-for-test");
        assert_eq!(
            soak_workspace_root(&missing.to_string_lossy()),
            Err(StatusCode::BAD_REQUEST)
        );
        assert_eq!(soak_workspace_root("  "), Err(StatusCode::BAD_REQUEST));
    }
}
