//! Native port of `blueprint/src/graph/barrier.mjs`: the freshness operations
//! `freshness_observe`, `freshness_barrier` and `freshness_reconcile`, and the workspace overlay
//! `freshness_overlay`.
//!
//! The legacy barrier waited for an external watcher process to apply its journal. Here the
//! authority is the store and the working tree: a read-only observation compares the watcher
//! clocks, the pending journal, the pending domains and a bounded live observation of the tree;
//! the barrier runs the same discovery refresh as `refresh` (which re-reads every content digest
//! and reseals the source observation) only when the observation is not already caught up, then
//! records a durable generation receipt. `freshness_reconcile` is that refresh with the paths it
//! changed reported.

use crate::api::{BlueprintError, BlueprintRequest, RequestContext};
use crate::delta_store::PendingDomains;
use crate::engine::{self, FreshnessObservation};
use crate::refresh_view::RefreshView;
use crate::store;
use rightkit_db::rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::time::Instant;

const PHASE2_PRODUCT_DOMAINS: [&str; 2] = ["doc", "semantic"];
const MAX_LISTED_PATHS: usize = 1000;

fn sqlite_error(error: rightkit_db::rusqlite::Error) -> BlueprintError {
    BlueprintError::new("blueprint_store_corrupt", error.to_string())
}

/// The watcher-owned state a barrier judges: the clocks, the journal, the latched gap and the
/// pending freshness domains.
#[derive(Debug, Clone, Default)]
pub struct WatchState {
    pub source_clock: u64,
    pub applied_clock: u64,
    pub event_gap: bool,
    pub pending_domains: Vec<String>,
    pub pending_events: u64,
    /// Dependents a batched refresh has not repaired yet (bogusyogi/rightkit#2014).
    pub pending_dependent_repairs: u64,
}

impl WatchState {
    /// True when something other than a phase-2 product (`doc`, `semantic`) is pending.
    pub fn source_gap_only(&self) -> bool {
        self.pending_domains
            .iter()
            .any(|domain| !PHASE2_PRODUCT_DOMAINS.contains(&domain.as_str()))
    }

    /// The clocks and the journal agree and no gap is latched.
    pub fn clocks_caught_up(&self) -> bool {
        !self.event_gap
            && self.applied_clock >= self.source_clock
            && self.pending_events == 0
            && self.pending_dependent_repairs == 0
    }
}

/// Read the `watch_state` rows and the unapplied journal count.
pub fn read_watch_state(connection: &Connection) -> Result<WatchState, BlueprintError> {
    let mut statement = connection
        .prepare("SELECT key, value FROM watch_state")
        .map_err(sqlite_error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(sqlite_error)?;
    let mut values: BTreeMap<String, String> = BTreeMap::new();
    for row in rows {
        let (key, value) = row.map_err(sqlite_error)?;
        values.insert(key, value);
    }
    let number = |key: &str| {
        values
            .get(key)
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    let pending_events: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM event_journal WHERE applied = 0",
            [],
            |row| row.get(0),
        )
        .map_err(sqlite_error)?;
    Ok(WatchState {
        source_clock: number("source_clock"),
        applied_clock: number("applied_clock"),
        event_gap: values.get("event_gap").map(String::as_str) == Some("1"),
        pending_domains: PendingDomains::from_stored(
            values.get("domains_pending").map_or("", String::as_str),
        )
        .domains()
        .to_vec(),
        pending_events: pending_events.max(0) as u64,
        pending_dependent_repairs: values
            .get(crate::store_delta::DEPENDENT_REPAIRS_KEY)
            .and_then(|text| {
                serde_json::from_str::<crate::store_delta::DependentRepairs>(text).ok()
            })
            // A value that does not parse still means repairs are pending.
            .map_or_else(
                || u64::from(values.contains_key(crate::store_delta::DEPENDENT_REPAIRS_KEY)),
                |pending| pending.paths.len() as u64,
            ),
    })
}

fn now_ms() -> u64 {
    engine::now_unix_ms()
}

#[cfg(test)]
mod dependent_repair_tests {
    use super::WatchState;

    #[test]
    fn pending_dependent_repairs_keep_the_graph_from_reading_caught_up() {
        let mut state = WatchState {
            source_clock: 7,
            applied_clock: 7,
            event_gap: false,
            pending_domains: Vec::new(),
            pending_events: 0,
            pending_dependent_repairs: 3,
        };
        assert!(!state.clocks_caught_up());
        state.pending_dependent_repairs = 0;
        assert!(state.clocks_caught_up());
    }
}

/// A random version-4 UUID text.
pub(crate) fn random_uuid() -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = rightkit_fs::digest::hex(&bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

struct Observed {
    generation_id: String,
    source_observation: Option<Value>,
    state: WatchState,
    freshness: Value,
}

fn observe_store(
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Observed, BlueprintError> {
    if !db_path.exists() {
        return Err(BlueprintError::new(
            "blueprint_store_missing",
            "graph store is missing",
        ));
    }
    let connection = store::open_store_read_only(db_path).map_err(engine::store_error)?;
    let envelope = store::read_generation_envelope(&connection)
        .map_err(engine::store_error)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    let generation_id = envelope.generation_id().unwrap_or_default().to_owned();
    let state = read_watch_state(&connection)?;
    drop(connection);
    let freshness = engine::generation_freshness_receipt(
        root,
        &generation_id,
        envelope.source_observation.as_ref(),
        None,
        FreshnessObservation::LiveBounded(context.deadline.remaining()),
    );
    Ok(Observed {
        generation_id,
        source_observation: envelope.source_observation,
        state,
        freshness,
    })
}

fn freshness_word(receipt: &Value) -> &str {
    receipt
        .get("freshness")
        .and_then(Value::as_str)
        .unwrap_or("unavailable")
}

fn base_receipt(
    root: &Path,
    observed: &Observed,
    barrier_result: &str,
    receipt_id: String,
    details: Value,
) -> Value {
    json!({
        "receiptId": receipt_id,
        "createdMs": now_ms(),
        "repoRoot": root.to_string_lossy(),
        "generationId": observed.generation_id,
        "sourceClock": observed.state.source_clock,
        "appliedClock": observed.state.applied_clock,
        "eventGap": observed.state.event_gap,
        "domainsPending": observed.state.pending_domains,
        "barrierResult": barrier_result,
        "details": details,
    })
}

fn caught_up_now(observed: &Observed) -> bool {
    observed.state.clocks_caught_up() && freshness_word(&observed.freshness) == "fresh"
}

fn observe(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let observed = observe_store(context, root, db_path)?;
    let caught_up = caught_up_now(&observed);
    let mut receipt = base_receipt(
        root,
        &observed,
        if caught_up { "caught_up" } else { "timeout" },
        format!("generation-readonly-{}", observed.generation_id),
        json!({"readOnly": true, "pendingEvents": observed.state.pending_events}),
    );
    if let Value::Object(object) = &mut receipt {
        object.insert("schemaVersion".into(), json!(1));
        object.insert("operation".into(), json!(request.method.as_str()));
        object.insert(
            "state".into(),
            json!(if caught_up { "fresh" } else { "stale" }),
        );
        object.insert("freshnessReceipt".into(), observed.freshness.clone());
        if request.input.get("includeOverlay").and_then(Value::as_bool) == Some(true) {
            let base = observed
                .source_observation
                .as_ref()
                .and_then(|value| value.get("head"))
                .and_then(Value::as_str);
            let overlay = crate::freshness_observation::observe_repository_freshness(root, base);
            object.insert(
                "repositoryObservation".into(),
                serde_json::to_value(overlay).unwrap_or(Value::Null),
            );
        }
    }
    Ok(receipt)
}

fn error_barrier_result(error: &BlueprintError) -> &'static str {
    if error.code == "deadline_exceeded" {
        "timeout"
    } else {
        "gap_blocked"
    }
}

/// Mark the journal superseded and unlatch the gap after a discovery refresh has re-read every
/// digest, and record the barrier receipt, in one transaction. A gap owed to a phase-2 product
/// (`doc`, `semantic`) stays latched: only `phase2_seal` clears those.
fn persist_receipt(
    db_path: &Path,
    receipt: &Value,
    reconciled: bool,
) -> Result<(), BlueprintError> {
    let mut connection = engine::open_store(db_path)?;
    let transaction = connection.transaction().map_err(sqlite_error)?;
    if reconciled {
        let state = read_watch_state(&transaction)?;
        let applied = state.applied_clock as i64;
        transaction
            .execute(
                "UPDATE event_journal SET applied = 2, applied_clock = ?1 WHERE applied = 0",
                params![applied],
            )
            .map_err(sqlite_error)?;
        if state.event_gap && !state.source_gap_only() {
            transaction
                .execute(
                    "INSERT INTO watch_state(key, value) VALUES ('event_gap', '0') \
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [],
                )
                .map_err(sqlite_error)?;
        }
    }
    let field = |key: &str| receipt.get(key).cloned().unwrap_or(Value::Null);
    transaction
        .execute(
            "INSERT INTO generation_receipt(receipt_id, created_ms, repo_root, generation_id, \
             source_clock, applied_clock, event_gap, barrier_result, details_json) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                field("receiptId").as_str().unwrap_or_default(),
                field("createdMs").as_i64().unwrap_or(0),
                field("repoRoot").as_str().unwrap_or_default(),
                field("generationId").as_str(),
                field("sourceClock").as_i64().unwrap_or(0),
                field("appliedClock").as_i64().unwrap_or(0),
                i64::from(field("eventGap").as_bool().unwrap_or(false)),
                field("barrierResult").as_str().unwrap_or("timeout"),
                field("details").to_string(),
            ],
        )
        .map_err(sqlite_error)?;
    transaction.commit().map_err(sqlite_error)
}

fn barrier(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let started = Instant::now();
    let before = observe_store(context, root, db_path)?;
    let target_clock = before.state.source_clock;
    let mut barrier_result = "caught_up";
    let mut error: Option<BlueprintError> = None;
    let mut reconciled = false;
    let mut refresh_mode = Value::Null;
    if !caught_up_now(&before) {
        reconciled = true;
        match engine::refresh_publish(request, context, root, db_path) {
            Ok(value) => {
                refresh_mode = value.get("refreshMode").cloned().unwrap_or(Value::Null);
            }
            Err(failure) => {
                if failure.code == "request_cancelled" {
                    return Err(failure);
                }
                barrier_result = error_barrier_result(&failure);
                error = Some(failure);
            }
        }
    }
    context.check().or_else(|failure| {
        if failure.code == "request_cancelled" {
            Err(failure)
        } else {
            Ok(())
        }
    })?;
    let after = observe_store(context, root, db_path).unwrap_or(before);
    if barrier_result == "caught_up" && !after.state.clocks_caught_up() && !reconciled {
        barrier_result = if after.state.event_gap {
            "gap_blocked"
        } else {
            "timeout"
        };
    }
    let mut receipt = base_receipt(
        root,
        &after,
        barrier_result,
        format!("generation-{}", random_uuid()),
        json!({
            "targetClock": target_clock,
            "elapsedMs": started.elapsed().as_millis() as u64,
            "allowDegraded": request.input.get("allowDegraded").and_then(Value::as_bool).unwrap_or(false),
            "reconciled": reconciled,
            "refreshMode": refresh_mode,
            "error": error.as_ref().map(|failure| failure.message.clone()),
        }),
    );
    persist_receipt(
        db_path,
        &receipt,
        reconciled && barrier_result == "caught_up",
    )?;
    if let Value::Object(object) = &mut receipt {
        object.insert("schemaVersion".into(), json!(1));
        object.insert("operation".into(), json!(request.method.as_str()));
        object.insert(
            "state".into(),
            json!(if barrier_result == "caught_up" {
                "fresh"
            } else {
                "stale"
            }),
        );
        object.insert("freshnessReceipt".into(), after.freshness);
        if let Some(failure) = error {
            object.insert(
                "error".into(),
                json!({"code": failure.code, "message": failure.message, "details": failure.details}),
            );
        }
    }
    Ok(receipt)
}

fn stored_hashes(db_path: &Path) -> Result<BTreeMap<String, String>, BlueprintError> {
    Ok(RefreshView::open(db_path)?
        .file_hashes()?
        .into_iter()
        .collect())
}

fn listed(paths: &BTreeSet<String>) -> Value {
    json!(paths.iter().take(MAX_LISTED_PATHS).collect::<Vec<_>>())
}

fn reconcile(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    if !db_path.exists() {
        return Err(BlueprintError::new(
            "blueprint_store_missing",
            "graph store is missing",
        ));
    }
    let before = stored_hashes(db_path)?;
    let outcome = engine::refresh_publish(request, context, root, db_path)?;
    let after = stored_hashes(db_path)?;
    let mut added = BTreeSet::new();
    let mut changed = BTreeSet::new();
    let mut removed = BTreeSet::new();
    let mut paths: HashSet<&String> = before.keys().collect();
    paths.extend(after.keys());
    for path in paths {
        match (before.get(path), after.get(path)) {
            (None, Some(_)) => {
                added.insert(path.clone());
            }
            (Some(_), None) => {
                removed.insert(path.clone());
            }
            (Some(left), Some(right))
                if crate::delta_store::normalize_digest(left)
                    != crate::delta_store::normalize_digest(right) =>
            {
                changed.insert(path.clone());
            }
            _ => {}
        }
    }
    let mode = outcome
        .get("refreshMode")
        .and_then(Value::as_str)
        .unwrap_or("rebuild")
        .to_owned();
    let applied = !(added.is_empty() && changed.is_empty() && removed.is_empty())
        || !matches!(mode.as_str(), "incremental_noop");
    let receipt_value = json!({
        "receiptId": format!("generation-{}", random_uuid()),
        "createdMs": now_ms(),
        "repoRoot": root.to_string_lossy(),
        "generationId": outcome.get("generationId").cloned().unwrap_or(Value::Null),
        "sourceClock": 0,
        "appliedClock": 0,
        "eventGap": false,
        "barrierResult": "caught_up",
        "details": {"reconcile": true, "refreshMode": mode},
    });
    let state = {
        let connection = store::open_store_read_only(db_path).map_err(engine::store_error)?;
        read_watch_state(&connection)?
    };
    let mut persisted = receipt_value;
    persisted["sourceClock"] = json!(state.source_clock);
    persisted["appliedClock"] = json!(state.applied_clock);
    persisted["eventGap"] = json!(state.event_gap);
    persist_receipt(db_path, &persisted, true)?;
    Ok(json!({
        "schemaVersion": 1,
        "operation": request.method.as_str(),
        "state": "fresh",
        "applied": applied,
        "refreshMode": mode,
        "generationId": outcome.get("generationId").cloned().unwrap_or(Value::Null),
        "counts": {"added": added.len(), "changed": changed.len(), "removed": removed.len()},
        "added": listed(&added),
        "changed": listed(&changed),
        "removed": listed(&removed),
        "receiptId": persisted["receiptId"].clone(),
    }))
}

fn overlay(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let (generation, observation) = engine::load_current_shared(db_path)?;
    engine::ensure_generation(request, &generation)?;
    context.check()?;
    let include_live = request.input.get("live").and_then(Value::as_bool) != Some(false);
    let overlay = crate::live_overlay::overlay(
        root,
        &generation,
        observation.as_ref(),
        include_live,
        &context.cancellation,
    );
    let receipt = engine::generation_freshness_receipt(
        root,
        &generation.generation_id,
        observation.as_ref(),
        None,
        FreshnessObservation::LiveBounded(context.deadline.remaining()),
    );
    context.check()?;
    Ok(json!({
        "schemaVersion": 1,
        "operation": request.method.as_str(),
        "generationId": generation.generation_id,
        "freshnessReceipt": receipt,
        "overlay": overlay,
    }))
}

/// Dispatch of the freshness operations.
pub(crate) fn execute(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    use crate::model::Operation;
    match request.method {
        Operation::FreshnessObserve => observe(request, context, root, db_path),
        Operation::FreshnessBarrier => barrier(request, context, root, db_path),
        Operation::FreshnessReconcile => reconcile(request, context, root, db_path),
        Operation::FreshnessOverlay => overlay(request, context, root, db_path),
        other => Err(BlueprintError::new(
            "unsupported_operation",
            format!("{} is not a freshness operation", other.as_str()),
        )),
    }
}
