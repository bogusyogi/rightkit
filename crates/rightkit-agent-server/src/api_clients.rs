//! Client-presence routes and the session/worker supervisor index (U-F).
//!
//! The lease table, the 409 rule and the exit rule are `rightkit_daemon::loopback::Presence`
//! (`DaemonState::presence`); this file keeps only the axum glue over it and the supervisor.
//!
//! Contract:
//!   POST   /clients                → attach a client (app/CLI), 409 on a second live "app"
//!   POST   /clients/{id}/heartbeat  → keep a client's lease alive
//!   DELETE /clients/{id}            → explicit detach
//!   GET    /clients                → list live (unexpired) clients
//!
//! Exit rule: once ANY client has ever attached, the daemon becomes eligible to
//! self-exit whenever the live-client refcount drops to zero (explicit detach,
//! or heartbeat silence past `EXPIRY_SECONDS`, reaped by a background sweep) —
//! after a `LINGER_SECONDS` grace window and only if nothing is in flight. A
//! daemon that has never seen a client (bare `{app} serve` for dev/tests)
//! never self-exits — see `Presence::should_shut_down`.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Json,
    routing::{delete, get, post},
    Router,
};
use rightkit_daemon::loopback::{AttachError, ClientRecord};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

#[cfg(feature = "benchmarks")]
use crate::api::now_iso;
use crate::api::{lock_recover, now_millis, DaemonState, LiveSession};
use crate::daemon::clients::{
    ClientId, ConnectionId, DaemonSupervisor, SessionId as SupervisorSessionId,
};
use crate::daemon::idle_eviction::{
    run_idle_eviction_sweep, IdleEvictionSweepReport, MutationDrainFence,
};
use crate::daemon::residency::{
    can_passivate_session, IdleEvictionMinutes, SessionResidencySnapshot, WorkerLifecycle,
    WorkerResidencySnapshot,
};
use std::sync::Arc;

/// Process-local supervisor authority shared by HTTP attach/heartbeat/detach
/// paths. The durable client map remains the wire-facing lease record; this
/// index enforces one identity model for connection ownership and reconnects.
static CLIENT_SUPERVISOR: std::sync::OnceLock<std::sync::Mutex<DaemonSupervisor>> =
    std::sync::OnceLock::new();

fn client_supervisor() -> &'static std::sync::Mutex<DaemonSupervisor> {
    CLIENT_SUPERVISOR
        .get_or_init(|| std::sync::Mutex::new(DaemonSupervisor::start_empty(Vec::new(), 0)))
}

pub(crate) fn supervisor_attach_session(client_id: &str, session_id: &str) {
    if let Ok(mut supervisor) = client_supervisor().lock() {
        let _ = supervisor.attach_session(
            &ClientId(client_id.to_string()),
            crate::daemon::clients::SessionId(session_id.to_string()),
        );
    }
}

pub(crate) fn supervisor_pause_session(client_id: &str, session_id: &str) -> Option<String> {
    let mut supervisor = client_supervisor().lock().ok()?;
    supervisor
        .attach_session(
            &ClientId(client_id.to_string()),
            crate::daemon::clients::SessionId(session_id.to_string()),
        )
        .ok()?;
    supervisor
        .acquire_pause_lease(
            &ClientId(client_id.to_string()),
            &crate::daemon::clients::SessionId(session_id.to_string()),
        )
        .ok()
        .map(|lease| lease.0)
}

pub(crate) fn supervisor_claim_worker(worker_id: &str, session_id: &str) {
    if let Ok(mut supervisor) = client_supervisor().lock() {
        let _ = supervisor.claim_worker(
            None,
            crate::daemon::clients::SessionId(session_id.to_string()),
            crate::daemon::clients::WorkerId(worker_id.to_string()),
        );
    }
}

pub(crate) fn supervisor_resume_session(client_id: &str, session_id: &str) {
    if let Ok(mut supervisor) = client_supervisor().lock() {
        let _ = supervisor.release_pause_for_session(
            &ClientId(client_id.to_string()),
            &crate::daemon::clients::SessionId(session_id.to_string()),
        );
    }
}

pub(crate) fn supervisor_seed_startup_residency(scheduled_work: usize) {
    if let Ok(mut supervisor) = client_supervisor().lock() {
        supervisor.set_scheduled_work(scheduled_work);
        let _ = supervisor.startup_residency();
    }
}

pub(crate) fn supervisor_release_worker(worker_id: &str) {
    if let Ok(mut supervisor) = client_supervisor().lock() {
        let _ = supervisor.release_worker(
            None,
            &crate::daemon::clients::WorkerId(worker_id.to_string()),
        );
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AttachClientRequest {
    kind: String,
    pid: i64,
    #[serde(default)]
    label: Option<String>,
    /// R26: the attaching code's statement that a person can see this client. Additive; absent
    /// is `false`.
    #[serde(default)]
    hosting_client: bool,
}

/// Whether an attach is a hosting client (R26; CodeRight RL15 rule 2). `app` always is. A `cli`
/// client is one only when its own attach code said so (`cli_presence`, from the command and a
/// terminal check) and its label is not one of the commands that never host, whatever the body
/// says: `mcp-server`, `acp-server` and `recipe-run` have no window a person sees.
///
/// Known gap against rule 2 ("never from anything a caller can set"): the attach site is another
/// process, so its decision arrives in the request body, and this route cannot tell that body
/// from one a holder of the daemon token wrote by hand. Such a caller can state the flag for a
/// label that is not refused here and so keep a hosted resident alive for as long as it
/// heartbeats. It cannot start one without a Membrane use, and it gains nothing the daemon token
/// does not already give. Closing it needs the daemon to identify the attaching process itself.
fn attach_is_hosting_client(kind: &str, label: Option<&str>, stated: bool) -> bool {
    if kind.trim().eq_ignore_ascii_case("app") {
        return true;
    }
    stated
        && !matches!(
            label.map(str::trim),
            Some("mcp-server" | "acp-server" | "recipe-run")
        )
}

pub fn client_routes() -> Router<DaemonState> {
    Router::new()
        .route("/clients", get(list_clients).post(attach_client))
        .route("/clients/{id}/heartbeat", post(heartbeat_client))
        .route("/clients/{id}", delete(detach_client))
}

async fn attach_client(
    State(state): State<DaemonState>,
    Json(req): Json<AttachClientRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let hosting_client =
        attach_is_hosting_client(&req.kind, req.label.as_deref(), req.hosting_client);
    let grant = state
        .presence
        .attach_as(
            &req.kind,
            req.pid,
            req.label,
            hosting_client,
            Instant::now(),
        )
        .map_err(|error| match error {
            AttachError::BadKind => StatusCode::BAD_REQUEST,
            AttachError::Conflict => StatusCode::CONFLICT,
            AttachError::Full => StatusCode::SERVICE_UNAVAILABLE,
        })?;

    let registered = client_supervisor()
        .lock()
        .map_err(|_| ())
        .and_then(|mut supervisor| {
            supervisor
                .register_client(
                    ClientId(grant.client_id.clone()),
                    ConnectionId(grant.client_id.clone()),
                )
                .map_err(|_| ())
        });
    if registered.is_err() {
        tracing::warn!(client_id = %grant.client_id, "client not registered with the supervisor");
    }

    Ok(Json(grant.to_json()))
}

async fn heartbeat_client(State(state): State<DaemonState>, Path(id): Path<String>) -> StatusCode {
    if state.presence.heartbeat(&id, Instant::now()) {
        if let Ok(mut supervisor) = client_supervisor().lock() {
            let _ = supervisor.heartbeat(&ClientId(id));
        }
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_FOUND
    }
}

async fn detach_client(State(state): State<DaemonState>, Path(id): Path<String>) -> StatusCode {
    if state.presence.detach(&id, Instant::now()) {
        if let Ok(mut supervisor) = client_supervisor().lock() {
            let _ = supervisor.disconnect(&ConnectionId(id));
        }
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_FOUND
    }
}

async fn list_clients(State(state): State<DaemonState>) -> Json<serde_json::Value> {
    let live: Vec<serde_json::Value> = state
        .presence
        .list(Instant::now())
        .iter()
        .map(ClientRecord::to_json)
        .collect();
    Json(serde_json::json!({ "clients": live }))
}

/// Remove expired client leases (the owner's `Presence::reap`) and release the supervisor's
/// connection for each one. Returns the number reaped.
pub(crate) fn reap_expired_clients(state: &DaemonState) -> usize {
    let now = Instant::now();
    let reaped = state.presence.reap(now);
    // R26: a hosted Membrane resident stops with the last hosting client.
    crate::membrane_binding::resident_host::tick(&state.presence);
    let live: std::collections::HashSet<String> = state
        .presence
        .list(now)
        .into_iter()
        .map(|client| client.client_id)
        .collect();
    if let Ok(mut supervisor) = client_supervisor().lock() {
        for id in supervisor.live_client_ids() {
            if !live.contains(&id.0) {
                let _ = supervisor.disconnect(&ConnectionId(id.0));
            }
        }
        // Durable wire leases expire immediately, while supervisor-owned
        // session/worker/pause relationships remain under disconnect grace.
        let _ = supervisor.reap_disconnect_grace(
            now,
            Duration::from_secs(state.presence.config().expiry_seconds),
        );
    }
    reaped
}

/// Startup guard decision: given the target health JSON of a candidate
/// existing daemon (as returned by `GET /health`) and this process's own
/// resolved database path, decide whether to refuse startup.
///
/// Returns `Ok(())` to proceed, `Err(message)` to refuse (caller prints the
/// message and exits 1). A non-OK / unreachable / malformed health response is
/// treated as "no live daemon there" — proceed. Different db paths always
/// proceed (tests use distinct temp DBs).
pub(crate) fn startup_guard_decision(
    existing_health: Option<&serde_json::Value>,
    own_db_path: &str,
    existing_url: &str,
) -> Result<(), String> {
    let Some(health) = existing_health else {
        return Ok(());
    };
    let ok = health.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    if !ok {
        return Ok(());
    }
    let Some(other_db) = health.get("databasePath").and_then(|v| v.as_str()) else {
        return Ok(());
    };
    if normalize_db_path(other_db) == normalize_db_path(own_db_path) {
        Err(format!(
            "daemon already running at {existing_url} on the same database; refusing to start a second"
        ))
    } else {
        Ok(())
    }
}

fn normalize_db_path(path: &str) -> String {
    std::path::Path::new(path)
        .canonicalize()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.to_string())
}

// ── RA-003: real worker residency snapshots + the production sweep ─────────
//
// `run_idle_eviction_sweep` (daemon/idle_eviction.rs) previously had no
// non-test caller: the resident `IdleEvictionLoop` only reaped expired
// client leases. The pieces below build a `WorkerResidencySnapshot` per
// supervisor-owned worker from live `DaemonState` (in-memory sessions, the
// client supervisor's attachment map, and `LiveTurnHandle` busy state) and
// drive the sweep from `main_runtime_server.rs`'s idle-eviction timer.
//
// `has_registered_cron_job` and `has_durable_scheduled_work` are always
// `false`: there is no session-scoped cron/durable-schedule registry
// anywhere in this codebase to query honestly (schedules are keyed by
// recipe/bot id, not by a live session id). The residency predicates in
// `daemon/residency.rs` are unmodified and remain fail-closed on every
// signal this producer *can* supply (busy, attached, descendant, missing
// timestamp) — see that module's doc comment for the full predicate list.

/// Process-local idle-eviction mutation fence, mirroring `CLIENT_SUPERVISOR`'s
/// `OnceLock` pattern above. One fence per daemon process guards every
/// mutating session handler against a concurrent eviction sweep.
static IDLE_MUTATION_FENCE: std::sync::OnceLock<MutationDrainFence> = std::sync::OnceLock::new();

pub(crate) fn idle_mutation_fence() -> &'static MutationDrainFence {
    IDLE_MUTATION_FENCE.get_or_init(MutationDrainFence::new)
}

/// Idle-eviction policy, read once from `{PREFIX}_IDLE_EVICTION_MINUTES`.
/// Unset or `0` keeps the existing (pre-RA-003) behavior — nothing is ever
/// evicted — so wiring this sweep into the resident loop does not change any
/// running daemon's behavior until an operator explicitly opts in.
pub(crate) fn idle_eviction_policy_from_env() -> IdleEvictionMinutes {
    match std::env::var(rightkit_agent_config::env_name("IDLE_EVICTION_MINUTES"))
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
    {
        Some(0) => IdleEvictionMinutes::Off,
        Some(minutes) => IdleEvictionMinutes::minutes(minutes),
        None => idle_minutes_unless_set(crate::harness_options::idle_evict()),
    }
}

/// Minutes without use before a session sleeps when `idle_evict` is on and
/// `{PREFIX}_IDLE_EVICTION_MINUTES` says nothing. Longer than a person usually leaves a chat between
/// two messages, so waking is rare; short enough that a day's finished sessions do not pile up.
const DEFAULT_IDLE_MINUTES: u64 = 30;

/// Sessions nobody uses that stay awake for the whole default age, those used last. Any beyond them
/// sleep after [`CROWDED_IDLE_MINUTES`].
const AWAKE_IDLE_SESSIONS: usize = 16;
const CROWDED_IDLE_MINUTES: u64 = 2;

/// The workers that keep the default age, and those beyond [`AWAKE_IDLE_SESSIONS`].
fn split_off_crowded(
    workers: Vec<crate::daemon::clients::WorkerOwner>,
    last_in_use_ms: impl Fn(&str) -> Option<u128>,
) -> (
    Vec<crate::daemon::clients::WorkerOwner>,
    Vec<crate::daemon::clients::WorkerOwner>,
) {
    let (mut idle, mut kept): (Vec<_>, Vec<_>) = workers
        .into_iter()
        .partition(crate::daemon::idle_eviction::is_idle_root);
    // Used last first; one without a known time counts as in use.
    idle.sort_by_key(|worker| {
        std::cmp::Reverse(last_in_use_ms(&worker.session_id.0).unwrap_or(u128::MAX))
    });
    let crowded = idle.split_off(idle.len().min(AWAKE_IDLE_SESSIONS));
    kept.append(&mut idle);
    (kept, crowded)
}

fn idle_minutes_unless_set(default_on: bool) -> IdleEvictionMinutes {
    if default_on {
        IdleEvictionMinutes::minutes(DEFAULT_IDLE_MINUTES)
    } else {
        IdleEvictionMinutes::Off
    }
}

/// Whether an operator chose the eviction age. Only then are finished children of a session that
/// stays put to sleep on their own: a parent may still follow up on one.
fn idle_minutes_are_set() -> bool {
    std::env::var_os(rightkit_agent_config::env_name("IDLE_EVICTION_MINUTES")).is_some()
}

/// Parse a `now_iso()`-formatted (`YYYY-MM-DDTHH:MM:SSZ`) timestamp back to
/// milliseconds since epoch. Returns `None` on any malformed input so a
/// corrupt/foreign timestamp fails closed (`MissingActivityTimestamp`)
/// instead of being silently treated as "just active".
fn parse_iso_to_millis(value: &str) -> Option<u128> {
    let seconds = rightkit_time::DateTime::parse_rfc3339(value)?.unix_seconds();
    u128::try_from(seconds)
        .ok()
        .map(|seconds| seconds.saturating_mul(1000))
}

/// Parent → direct-children map over every currently live in-memory session,
/// used to walk one worker's tree (root session plus subagent descendants).
fn session_children_map(
    sessions: &HashMap<String, Arc<LiveSession>>,
) -> HashMap<String, Vec<String>> {
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    for session in sessions.values() {
        if let Some(parent) = &session.parent_session_id {
            children
                .entry(parent.clone())
                .or_default()
                .push(session.id.clone());
        }
    }
    children
}

/// Pre-order ids of `root` plus every transitive descendant.
fn session_tree_ids(children: &HashMap<String, Vec<String>>, root: &str) -> Vec<String> {
    let mut result = vec![root.to_string()];
    let mut stack = vec![root.to_string()];
    while let Some(id) = stack.pop() {
        if let Some(kids) = children.get(&id) {
            for kid in kids {
                result.push(kid.clone());
                stack.push(kid.clone());
            }
        }
    }
    result
}

/// True if any transitive descendant of `id` currently owns a live engine
/// turn (`LiveTurnHandle::is_active`). This is the busy signal that must
/// block passivation/eviction of an ancestor even when the ancestor itself
/// is idle.
pub(crate) fn has_active_descendant(
    sessions: &HashMap<String, Arc<LiveSession>>,
    children: &HashMap<String, Vec<String>>,
    id: &str,
) -> bool {
    let Some(kids) = children.get(id) else {
        return false;
    };
    kids.iter().any(|kid| {
        sessions
            .get(kid)
            .is_some_and(|session| session.live_turn_handle.is_active())
            || has_active_descendant(sessions, children, kid)
    })
}

fn session_residency_snapshot(
    sessions: &HashMap<String, Arc<LiveSession>>,
    children: &HashMap<String, Vec<String>>,
    id: &str,
) -> SessionResidencySnapshot {
    let Some(session) = sessions.get(id) else {
        // The tree was walked a moment ago and this id is already gone
        // (concurrent removal). Fail closed: never eligible.
        return SessionResidencySnapshot {
            is_session_active: true,
            has_active_descendant: false,
            attached_clients: 0,
            has_registered_heartbeat: false,
            has_registered_cron_job: false,
            has_durable_scheduled_work: false,
            last_activity_at_ms: None,
        };
    };
    let attached_clients = supervisor_attached_client_count(id);
    let updated_at = lock_recover(&session.updated_at, "session.updated_at").clone();
    let last_in_use = crate::session_release::last_in_use_ms(id);
    SessionResidencySnapshot {
        is_session_active: crate::session_release::in_use_now(session),
        has_active_descendant: has_active_descendant(sessions, children, id),
        attached_clients,
        // No independent heartbeat registry exists beyond client attachment
        // (DL-006's supervisor is the sole presence authority) — an attached
        // live client is the only "heartbeat" this daemon can observe.
        has_registered_heartbeat: attached_clients != 0,
        has_registered_cron_job: false,
        has_durable_scheduled_work: false,
        last_activity_at_ms: parse_iso_to_millis(&updated_at)
            .map(|updated| updated.max(last_in_use.unwrap_or_default())),
    }
}

/// Build one worker's residency snapshot from live `DaemonState`. Public so
/// tests in this module and `main_runtime_server.rs`'s wiring share one
/// implementation.
pub(crate) fn build_worker_residency_snapshot(
    state: &DaemonState,
    worker: &crate::daemon::clients::WorkerOwner,
) -> WorkerResidencySnapshot {
    let sessions = lock_recover(&state.sessions, "sessions");
    let root_id = worker.session_id.0.as_str();
    if !sessions.contains_key(root_id) {
        // The claimed root session no longer exists in memory (already
        // ended some other way). Fail closed: not ready, no sessions.
        return WorkerResidencySnapshot {
            lifecycle: WorkerLifecycle::Failed,
            is_connected: false,
            is_stopping: false,
            has_owner_client: false,
            is_preparing_update_restart: false,
            sessions: Vec::new(),
        };
    }
    let children = session_children_map(&sessions);
    let tree_ids = session_tree_ids(&children, root_id);
    let session_snapshots = tree_ids
        .iter()
        .map(|id| session_residency_snapshot(&sessions, &children, id))
        .collect();
    let has_owner_client = worker
        .client_id
        .as_ref()
        .is_some_and(|client_id| supervisor_client_is_live(&client_id.0));
    let is_connected = worker.client_id.is_none() || has_owner_client;
    WorkerResidencySnapshot {
        lifecycle: WorkerLifecycle::Ready,
        is_connected,
        is_stopping: false,
        has_owner_client,
        is_preparing_update_restart: false,
        sessions: session_snapshots,
    }
}

/// Same tree-walk `build_worker_residency_snapshot` performs, returned as
/// bare ids (not snapshots) so eviction/passivation can act on them.
/// `SessionResidencySnapshot` carries no identity, so this is recomputed
/// rather than threaded through the sweep's generic `WorkerResidencySnapshot`
/// return type.
fn worker_tree_ids(
    state: &DaemonState,
    worker: &crate::daemon::clients::WorkerOwner,
) -> Vec<String> {
    let sessions = lock_recover(&state.sessions, "sessions");
    let root_id = worker.session_id.0.as_str();
    if !sessions.contains_key(root_id) {
        return Vec::new();
    }
    let children = session_children_map(&sessions);
    session_tree_ids(&children, root_id)
}

/// Interrupt and remove every live in-memory session in `ids`, then
/// best-effort persist a terminal "dormant" status for each — the same
/// shutdown shape `kill_session` uses (see `api_sessions/lifecycle.rs`), so
/// an evicted worker leaves storage in the same state an explicit kill does.
#[cfg(feature = "benchmarks")]
pub(crate) fn terminate_sessions(state: &DaemonState, ids: &[String]) {
    terminate_sessions_with(state, ids, true);
}

/// The one teardown for sessions the daemon ends itself: stops them in memory, then persists
/// their dormant status. `interrupt` is false when the sessions finished on their own.
#[cfg(feature = "benchmarks")]
pub(crate) fn terminate_sessions_with(state: &DaemonState, ids: &[String], interrupt: bool) {
    if ids.is_empty() {
        return;
    }
    stop_live_sessions(state, ids, interrupt);
    if let Some(store) = state.storage.clone() {
        let now = now_iso();
        let ids = ids.to_vec();
        tokio::spawn(async move {
            let s = store.lock().await;
            for id in ids {
                if let Err(error) = s.update_session_status(&id, "dormant", &now) {
                    tracing::warn!(session_id = %id, %error, "idle eviction status update failed");
                }
            }
        });
    }
}

/// Removes `ids` from the live map, interrupts them when asked, kills their background shells
/// and clears their pending prompts. An idle session goes through
/// [`crate::session_release::put_to_sleep`] instead, which never stops one in use.
#[cfg(feature = "benchmarks")]
pub(crate) fn stop_live_sessions(
    state: &DaemonState,
    ids: &[String],
    interrupt: bool,
) -> Vec<Arc<LiveSession>> {
    let removed: Vec<Arc<LiveSession>> = {
        let mut sessions = lock_recover(&state.sessions, "sessions");
        ids.iter().filter_map(|id| sessions.remove(id)).collect()
    };
    for session in &removed {
        if interrupt {
            if let Some(tx) = &session.interrupt_tx {
                let _ = tx.send(true);
            }
        }
        // The engine ends at its next idle point even when something still holds the session.
        session.mark_removed();
        session.kill_background_shells();
        lock_recover(&session.pending_questions, "session.pending_questions").clear();
        lock_recover(&session.pending_plans, "session.pending_plans").clear();
    }
    removed
}

/// Whole-tree eviction (RA-003): stop every session under `worker`, matching
/// `evict_worker`'s contract in `run_idle_eviction_sweep` ("must stop the
/// complete worker tree, not only its root session").
pub(crate) fn evict_worker_tree(
    state: &DaemonState,
    worker: &crate::daemon::clients::WorkerOwner,
) -> Result<(), String> {
    let ids = worker_tree_ids(state, worker);
    crate::session_release::put_to_sleep(state, &ids)
        .inspect_err(|reason| tracing::info!(%reason, "idle eviction skipped a session"))?;
    supervisor_release_worker(&worker.worker_id.0);
    Ok(())
}

/// Passivate only the non-root descendants of `worker` that
/// `can_passivate_session` allows. The root session is never passivated here
/// — it remains owned by whole-worker eviction, per `residency.rs`'s doc
/// comment on `can_passivate_session`.
pub(crate) fn passivate_idle_children(
    state: &DaemonState,
    worker: &crate::daemon::clients::WorkerOwner,
    policy: IdleEvictionMinutes,
    now_ms: u128,
) -> Result<(), String> {
    if !idle_minutes_are_set() {
        return Ok(());
    }
    let root_id = worker.session_id.0.clone();
    let to_passivate: Vec<String> = {
        let sessions = lock_recover(&state.sessions, "sessions");
        if !sessions.contains_key(root_id.as_str()) {
            return Ok(());
        }
        let children = session_children_map(&sessions);
        let tree_ids = session_tree_ids(&children, &root_id);
        tree_ids
            .into_iter()
            .filter(|id| id != &root_id)
            .filter(|id| sessions.contains_key(id))
            .filter(|id| {
                let snapshot = session_residency_snapshot(&sessions, &children, id);
                let has_non_passive_descendants = children.get(id).is_some_and(|kids| {
                    kids.iter().any(|kid| {
                        has_active_descendant(&sessions, &children, kid)
                            || sessions
                                .get(kid)
                                .is_some_and(|s| s.live_turn_handle.is_active())
                    })
                });
                can_passivate_session(
                    &snapshot,
                    true,
                    has_non_passive_descendants,
                    false,
                    policy,
                    now_ms,
                )
            })
            .collect()
    };
    // One at a time: a child that came into use since stays, the others still sleep.
    for id in to_passivate {
        if let Err(reason) = crate::session_release::put_to_sleep(state, &[id]) {
            tracing::debug!(%reason, "an idle child session was not put to sleep");
        }
    }
    Ok(())
}

static IDLE_PASSIVATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static IDLE_EVICTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Content-free process-lifetime counters from completed idle sweeps.
pub(crate) fn idle_resource_metrics() -> serde_json::Value {
    serde_json::json!({
        "passivations": IDLE_PASSIVATIONS.load(Ordering::Relaxed),
        "evictions": IDLE_EVICTIONS.load(Ordering::Relaxed),
        "mutationDrainFenced": idle_mutation_fence().is_fenced(),
        "activeMutations": idle_mutation_fence().active_mutations(),
    })
}

/// The production idle-eviction sweep (RA-003): the resident timer's
/// non-test caller for `run_idle_eviction_sweep`. Builds real snapshots from
/// `state`, refreshes every candidate under the mutation fence before
/// evicting (per `run_idle_eviction_sweep`'s own re-check contract), and
/// returns the same report the timer used to discard.
pub(crate) fn run_daemon_idle_eviction_sweep(
    state: &DaemonState,
    policy: IdleEvictionMinutes,
) -> IdleEvictionSweepReport {
    let workers = client_supervisor()
        .lock()
        .map(|supervisor| supervisor.worker_owners())
        .unwrap_or_default();
    let now_ms = now_millis();
    let sweep = |workers, policy| {
        run_idle_eviction_sweep(
            workers,
            policy,
            now_ms,
            crate::daemon::idle_eviction::EvictionDrain {
                fence: idle_mutation_fence(),
                timeout: Duration::from_secs(5),
            },
            |worker| Ok(build_worker_residency_snapshot(state, worker)),
            |worker, _snapshot, policy, now_ms| {
                passivate_idle_children(state, worker, policy, now_ms)
            },
            |worker| evict_worker_tree(state, worker),
        )
    };
    // The default age alone would keep every session of a busy half hour, at about 1 MB each.
    let (kept, crowded) = if policy == IdleEvictionMinutes::Off || idle_minutes_are_set() {
        (workers, Vec::new())
    } else {
        let sessions = lock_recover(&state.sessions, "sessions");
        split_off_crowded(workers, |id| {
            let updated_at =
                lock_recover(&sessions.get(id)?.updated_at, "session.updated_at").clone();
            let last_in_use = crate::session_release::last_in_use_ms(id);
            parse_iso_to_millis(&updated_at).max(last_in_use)
        })
    };
    let mut report = sweep(kept, policy);
    if !crowded.is_empty() {
        report.add(sweep(
            crowded,
            IdleEvictionMinutes::minutes(CROWDED_IDLE_MINUTES),
        ));
    }
    IDLE_PASSIVATIONS.fetch_add(report.passivated_workers as u64, Ordering::Relaxed);
    IDLE_EVICTIONS.fetch_add(report.evicted_workers as u64, Ordering::Relaxed);
    report
}

pub(crate) fn supervisor_worker_owners() -> Vec<crate::daemon::clients::WorkerOwner> {
    client_supervisor()
        .lock()
        .map(|supervisor| supervisor.worker_owners())
        .unwrap_or_default()
}

pub(crate) fn supervisor_attached_client_count(session_id: &str) -> usize {
    client_supervisor()
        .lock()
        .map(|supervisor| {
            supervisor.attached_client_count(&SupervisorSessionId(session_id.to_string()))
        })
        .unwrap_or(0)
}

pub(crate) fn supervisor_client_is_live(client_id: &str) -> bool {
    client_supervisor()
        .lock()
        .map(|supervisor| supervisor.client_is_live(&ClientId(client_id.to_string())))
        .unwrap_or(false)
}

#[cfg(test)]
mod idle_default_tests {
    use super::{idle_minutes_unless_set, IdleEvictionMinutes, DEFAULT_IDLE_MINUTES};

    #[test]
    fn idle_sessions_beyond_the_newest_few_are_crowded() {
        use crate::daemon::clients::{SessionId, WorkerId, WorkerOwner};
        let worker = |prefix: &str, n: usize| WorkerOwner {
            worker_id: WorkerId(format!("{prefix}{n}")),
            client_id: None,
            session_id: SessionId(n.to_string()),
        };
        let mut workers: Vec<_> = (0..20).map(|n| worker("idle-root:", n)).collect();
        workers.push(worker("client-owned:", 99));
        let (kept, crowded) = super::split_off_crowded(workers, |id| id.parse().ok());
        let ids = |workers: &[WorkerOwner]| {
            let mut ids: Vec<usize> = workers
                .iter()
                .filter_map(|worker| worker.session_id.0.parse().ok())
                .collect();
            ids.sort_unstable();
            ids
        };
        assert_eq!(ids(&crowded), [0, 1, 2, 3]);
        assert_eq!(kept.len(), super::AWAKE_IDLE_SESSIONS + 1);
        assert!(ids(&kept).contains(&99));
    }

    #[test]
    fn eviction_is_off_unless_the_switch_turns_the_default_on() {
        assert_eq!(idle_minutes_unless_set(false), IdleEvictionMinutes::Off);
        assert_eq!(
            idle_minutes_unless_set(true),
            IdleEvictionMinutes::minutes(DEFAULT_IDLE_MINUTES)
        );
    }
}

#[cfg(test)]
mod hosting_client_tests {
    use super::attach_is_hosting_client;

    #[test]
    fn the_desktop_always_hosts_and_a_cli_only_when_its_attach_code_said_so() {
        assert!(attach_is_hosting_client("app", None, false));
        assert!(attach_is_hosting_client("APP", Some("desktop"), false));
        assert!(attach_is_hosting_client("cli", Some("interactive"), true));
        assert!(attach_is_hosting_client("cli", Some("run"), true));
        assert!(!attach_is_hosting_client("cli", Some("run"), false));
        assert!(!attach_is_hosting_client("cli", None, false));
    }

    #[test]
    fn a_command_with_no_window_never_hosts_whatever_the_body_says() {
        for label in ["mcp-server", "acp-server", "recipe-run", " mcp-server "] {
            assert!(!attach_is_hosting_client("cli", Some(label), true));
        }
    }
}
