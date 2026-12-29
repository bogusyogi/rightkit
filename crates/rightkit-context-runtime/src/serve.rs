//! Membrane resident: the process `membrane serve` (stdin held open by the host app) runs for as
//! long as the host app runs.
//!
//! `run_resident` is the entry and owns the lifecycle. It starts the stdin-closed parent watch and
//! stop-signal watchers, takes the owner lock through `service::start_resident_engine`
//! (before any store opens; losing it is `ResidentExit::AlreadyServing`), then `run` opens
//! the stores, starts background review, binds the owner-only endpoint through
//! `service::start_endpoint`, publishes `resident.json` and serves until asked to stop.
//! Watchers, Blueprint refresh and indexers run for as long as the process does.
//!
//! The `(method, url, body) -> (status, body)` table in `route` is the memory, planner,
//! push and freshness logic behind `explicit_memory_response`; the
//! endpoint's ops (`pull`, `push`, `blueprint`, `status`, `hook`) are answered in `service`.

use crate::catalog::ContextCatalog;
use crate::memdb::MemDb;
use crate::scope::{normalize_scope, scope_chain};
use crate::store::{
    ExternalLifecycleStage, MemoryBatchError, MemoryBatchRequest, MemoryEventContext,
    MemoryLifecycleInputV1, MemoryLifecycleOperationV1, MemoryStore, VerifiedMemoryActor,
};
use rightkit_context_federation::deadline::Deadline;
use rightkit_fs::digest::sha256_bytes;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

mod requests;
mod resident_run;
mod run_entry;
use requests::{
    analysis_response, anchor_retrieve_response, best_effort_event_context,
    claims_reserved_adapt_authority, configured_analysis_directory, configured_workspace_root,
    event_context, federate_route_response, freshness_response_body, json_body,
    lifecycle_input_from_json, now_unix_ms, observable_query_response,
    observation_response_and_publish, preview, public_write_guard_defaults, record_http_rejection,
    remember_failure, route_path, str_list,
};
pub(crate) use requests::{
    explicit_memory_response, inherited_push_control, observation_body_response,
};
pub use requests::{push_request_control, with_inherited_push_control};
pub use resident_run::run_resident;
use resident_run::{remove_resident_json, route_with_context_ingest_lease, write_resident_json};
pub(crate) use run_entry::run;

const MAX_BODY_BYTES: usize = 1 << 20;

/// Existing request-owned control passed into Push by the transport integrator.
/// Serve owns request lifetime; Push only observes this control.
#[derive(Clone)]
pub struct PushRequestControl {
    pub deadline: Deadline,
    pub cancellation: CancellationToken,
}

thread_local! {
    static INHERITED_PUSH_CONTROL: std::cell::RefCell<Option<PushRequestControl>> =
        const { std::cell::RefCell::new(None) };
}

const MAX_QUERY_CHARS: usize = 8 * 1024;
const MAX_CONTENT_CHARS: usize = 256 * 1024;
const MAX_RECALL_K: u64 = 50;
static TASTE_REQUEST_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
const DEFAULT_ANCHOR_RETRIEVE_BYTES: usize = 64 * 1024;
const MAX_ANCHOR_RETRIEVE_BYTES: usize = 256 * 1024;
const RESERVED_ADAPT_ADMISSION_REASON: &str = "reserved_adapt_authority";
struct PromptTelemetryWorker {
    running: crate::wake::Wake,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PromptTelemetryWorker {
    fn stop(mut self) -> Result<(), String> {
        self.running.close();
        self.thread
            .take()
            .ok_or_else(|| "cortex prompt telemetry worker handle missing".to_string())?
            .join()
            .map_err(|_| "cortex prompt telemetry drain panicked".to_string())
    }
}

impl Drop for PromptTelemetryWorker {
    fn drop(&mut self) {
        self.running.close();
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                stderr_line!("membrane prompt telemetry worker panicked");
            }
        }
    }
}

/// Which origin scope an observable-event read runs under. Chosen by the route the caller hit,
/// never by a field in the request body — Taste must not be able to widen itself to
/// assistant/model/tool origin simply by asking for it, which is why the two routes exist
/// separately instead of one route with a scope parameter.
enum ObservableQueryRoute {
    Taste,
    Insights,
    ForgeTimeAccounting,
}

#[allow(clippy::too_many_arguments)]
fn record_external_or_500(
    store: &MemoryStore,
    context: &MemoryEventContext,
    operation: &str,
    stage: ExternalLifecycleStage,
    status: &str,
    reason_code: &str,
    memory_id: Option<&str>,
    scope_id: Option<&str>,
    artifact_family: &str,
    producer: &str,
    quantity: usize,
) -> Option<(u16, String)> {
    store
        .record_external_lifecycle(
            context,
            operation,
            crate::store::ExternalOutcome {
                stage,
                status,
                reason_code,
            },
            crate::store::ExternalRecord {
                memory_id,
                scope_id,
                artifact_family,
                producer,
            },
            quantity,
        )
        .err()
        .map(|_| {
            (
                500,
                serde_json::json!({ "error": "external lifecycle accounting unavailable" })
                    .to_string(),
            )
        })
}

static RESIDENT_CATALOG_PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

static OBSERVATION_WINDOWS_IN_FLIGHT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

// ---- G3B planner surface --------------------------------------------------
//
// Planner routes are failure-isolated from memory routes. Each planner handler
// catches panics, timeouts, and SQLite failures and returns a bounded error
// payload WITHOUT mutating the `store`. The metrics + latency trackers are
// independent of the catalog — a planner crash leaves `get`/`put` entirely
// unaffected.

// ============================================================================
// resident.json: who is serving, and proof they are alive.
// ============================================================================

const RESIDENT_REFRESH: Duration = Duration::from_secs(10);

/// Path of this process's `resident.json`, set only by the instance that owns the
/// lock, so a second instance's exit never removes the owner's file.
static RESIDENT_JSON: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Publishes `resident.json` and refreshes its `ts` every 10 s while alive.
/// Dropping it stops the refresh and removes the file.
struct ResidentFile {
    stop: crate::wake::Wake,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ResidentFile {
    fn publish(endpoint: &str, generation: u64) -> Result<Self, String> {
        let path = crate::paths::resident_json_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
        let started = now_unix_ms();
        write_resident_json(&path, endpoint, generation, started)
            .map_err(|error| format!("write {}: {error}", path.display()))?;
        RESIDENT_JSON.set(path.clone()).unwrap_or_default();
        let stop = crate::wake::Wake::new();
        let thread_stop = stop.clone();
        let endpoint = endpoint.to_owned();
        let thread = std::thread::Builder::new()
            .name("membrane-resident-json".into())
            .spawn(move || {
                while !thread_stop.is_closed() {
                    thread_stop.wait(RESIDENT_REFRESH);
                    if thread_stop.is_closed() {
                        break;
                    }
                    if let Err(error) = write_resident_json(&path, &endpoint, generation, started) {
                        crate::lifecycle_log::emit(json!({
                            "event": "resident_json_refresh_failed",
                            "stage": "failed",
                            "path": path,
                            "error": error.to_string(),
                        }));
                    }
                }
            })
            .map_err(|error| format!("start resident.json refresh: {error}"))?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for ResidentFile {
    fn drop(&mut self) {
        self.stop.close();
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                stderr_line!("membrane resident.json refresh thread panicked");
            }
        }
        remove_resident_json();
    }
}

// ============================================================================
// Lifetime: the resident exits within 2 s of its parent (stdin pipe closed), and on SIGTERM or
// CTRL_CLOSE. Drain is cooperative; the watchdog makes the 2 s bound hold.
// ============================================================================

const FORCED_EXIT_AFTER: Duration = Duration::from_millis(1000);
static EXIT_WATCHDOG_STARTED: AtomicBool = AtomicBool::new(false);
static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Why the parent watch ended. The parent holds the write end of this process's stdin pipe for
/// as long as it lives, so the pipe closing is the parent going (even by SIGKILL).
const PARENT_STDIN_CLOSED: &str = "parent_exited";

#[cfg(unix)]
mod sys {
    use super::STOP_REQUESTED;

    pub(super) fn wait_stop() {
        if !rightkit_sys::stop_signal::wait() {
            rightkit_wait::named("stop signal pipe").settle(std::time::Duration::from_secs(1));
        }
    }

    pub(super) fn install_stop_handlers() {
        rightkit_sys::stop_signal::install(&STOP_REQUESTED);
    }
}

#[cfg(windows)]
mod sys {
    use super::STOP_REQUESTED;
    use std::sync::atomic::Ordering;

    fn stop_wake() -> &'static crate::wake::Wake {
        static WAKE: std::sync::OnceLock<crate::wake::Wake> = std::sync::OnceLock::new();
        WAKE.get_or_init(crate::wake::Wake::new)
    }

    pub(super) fn wait_stop() {
        stop_wake().wait(crate::wake::BACKSTOP);
    }

    const CTRL_C_EVENT: u32 = 0;
    const CTRL_BREAK_EVENT: u32 = 1;
    const CTRL_CLOSE_EVENT: u32 = 2;
    const CTRL_LOGOFF_EVENT: u32 = 5;
    const CTRL_SHUTDOWN_EVENT: u32 = 6;

    fn on_ctrl(kind: u32) -> bool {
        match kind {
            CTRL_C_EVENT | CTRL_BREAK_EVENT => {
                STOP_REQUESTED.store(true, Ordering::SeqCst);
                stop_wake().notify();
                true
            }
            CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT => {
                STOP_REQUESTED.store(true, Ordering::SeqCst);
                stop_wake().notify();
                rightkit_wait::named("console close drain")
                    .settle(std::time::Duration::from_secs(2));
                true
            }
            _ => false,
        }
    }

    pub(super) fn install_stop_handlers() {
        rightkit_sys::console::install_ctrl_handler(on_ctrl).unwrap_or_default();
    }
}

// ============================================================================
// Entrypoints
// ============================================================================

/// How a `membrane serve` invocation ended without error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResidentExit {
    /// Served until the parent went, a stop signal arrived, or the endpoint ended.
    Stopped,
    /// Another resident already holds the owner lock; this one did nothing.
    AlreadyServing,
}

#[cfg(all(test, windows))]
mod outside_path_route_tests {
    use super::*;

    #[test]
    fn anchor_retrieve_refuses_a_network_repo_or_anchor_by_its_text() {
        let net = r"\\name.invalid\share";
        let local = env!("CARGO_MANIFEST_DIR");
        for (repo, anchor) in [(net, "a"), (local, net)] {
            let body = json!({"repo": repo, "anchor": anchor}).to_string();
            let (status, answer) = anchor_retrieve_response(&body);
            assert_eq!(status, 403, "{repo} {anchor}");
            assert!(answer.contains(crate::outside_path::REFUSED), "{answer}");
        }
    }
}
