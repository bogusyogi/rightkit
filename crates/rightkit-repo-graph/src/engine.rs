//! Canonical in-process Blueprint operation.
//!
//! This is the single owner of repository graph construction, publication,
//! status, and generation-bound query dispatch.  It deliberately has no
//! resident-service or process dependency.

use crate::api::{BlueprintError, BlueprintOperation, BlueprintRequest, RequestContext};
use crate::delta_store::{self, ApplyOptions, EventKind, FactBatch, FileDelta};
pub(crate) use crate::engine_support::{
    is_build_seed, now_unix_ms, open_store, store_error, verified_construction_reason,
    VerifiedConstructionReason, BATCHED_BUILD_SEED_DIGEST,
};
use crate::freshness::{stable_read_with_limit, StableReadError, MAX_SOURCE_FILE_BYTES};
use crate::graph::{self, GraphGeneration, GraphOptions};
use crate::model::Operation;
use crate::query;
use crate::refresh_view::{RefreshView, StoredEnvelope};
use crate::security::{canonical_root, is_confined_path};
use crate::store::{self, Generation, StoreError};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Native graph/store operation used by one-shot callers and resident hosts.
#[derive(Debug, Default)]
pub struct NativeBlueprintOperation;

/// Return the canonical Blueprint operation.  The returned trait object is
/// intentionally stateless; all durable state lives at the request root.
pub fn native_blueprint_operation() -> Arc<dyn BlueprintOperation> {
    Arc::new(NativeBlueprintOperation)
}

impl BlueprintOperation for NativeBlueprintOperation {
    fn execute(
        &self,
        request: &BlueprintRequest,
        context: &RequestContext,
    ) -> Result<Value, BlueprintError> {
        let entered = Instant::now();
        crate::answer_label::begin_call();
        let mut paging = None;
        let mut result = self.execute_unfitted(request, context, &mut paging)?;
        let serialization_started = Instant::now();
        let labelled = crate::answer_label::labelled(request.method);
        let coverage = labelled.then(crate::answer_label::take_coverage).flatten();
        let scope = labelled.then(crate::answer_label::take_scope).flatten();
        // The read-only inventory check (02.12) runs once, however often a page is re-cut.
        let mut inventory: Option<Value> = None;
        let mut attach = |result: &mut Value| -> Result<(), BlueprintError> {
            if !labelled {
                return Ok(());
            }
            // Answer-time check (02.5): the cited files are re-hashed, read-only, before labelling.
            if !matches!(request.method, Operation::Status | Operation::DbStatus) {
                if let Ok(root) = confined_root(request, context) {
                    crate::answer_verify::attach(result, &root);
                    crate::staged_refresh::attach(result, &store_path(&root));
                    // Read-only inventory check for reverse questions (02.12).
                    if crate::answer_label::reverse_dependent(request.method)
                        && request.input.get("inventoryCheck").and_then(Value::as_bool)
                            != Some(false)
                    {
                        let check = inventory.get_or_insert_with(|| {
                            let mut receipt = json!({});
                            crate::inventory_check::attach(&mut receipt, &root, &store_path(&root));
                            receipt["inventoryCheck"].take()
                        });
                        if let Value::Object(object) = result {
                            object.insert("inventoryCheck".into(), check.clone());
                        }
                    }
                }
            }
            crate::answer_label::attach_label(
                result,
                request.method,
                coverage.clone(),
                scope.clone(),
            );
            // Fail-closed admission (02.11): a request that needs `exact` is refused without a
            // valid certificate.
            crate::certificate::require_exact(&request.input, result)
        };
        // #554: a result that no operation fitted itself (doctor, findings, snapshots, document
        // truth, and any future one) is cut to the request's byte bound with `byte_ceiling`
        // omissions, never rejected as `blueprint_oversized`. The map export answers with a path
        // and counts and is not cut. A frontier answer is paged here, after its receipts are
        // known, so nothing shortens a list behind its cursor's back.
        match paging {
            Some((paging_request, generation_id)) => query::deliver_page(
                &mut result,
                &paging_request,
                request,
                context,
                &generation_id,
                attach,
            )?,
            None if request.method == Operation::Export => attach(&mut result)?,
            None => query::deliver_cursor_page(&mut result, request, context, attach, |shorter| {
                self.execute_unfitted(shorter, context, &mut None)
            })?,
        }
        if crate::answer_label::timed(request.method) {
            crate::answer_label::attach_timing(
                &mut result,
                entered,
                serialization_started.elapsed(),
                request
                    .input
                    .get("processStartedAtMs")
                    .and_then(Value::as_u64),
            );
        }
        Ok(result)
    }
}

impl NativeBlueprintOperation {
    fn execute_unfitted(
        &self,
        request: &BlueprintRequest,
        context: &RequestContext,
        paging: &mut Option<(BlueprintRequest, String)>,
    ) -> Result<Value, BlueprintError> {
        context.check()?;
        if request.method == Operation::Changes {
            // Argument validation precedes every store and graph read: a request that names no
            // reference answers at once instead of after the identity of the whole store is built.
            crate::lib_application_snapshots::require_change_reference(&request.input)?;
        }
        let root = confined_root(request, context)?;
        check_paths(request, &root)?;
        crate::graph_dir::retire_legacy_graph(&root);
        let db_path = store_path(&root);
        if crate::answer_label::labelled(request.method) {
            crate::answer_label::note_scope(crate::analysis_scope::scope_value(&root, &db_path));
        }
        // A read that finds no readable generation while a build holds the lease is answered as
        // that build in flight, as `status` does, whichever window of the build it lands in.
        match self.route(request, context, &root, &db_path, paging) {
            Err(error) if reads_stored_generation(request.method) => {
                Err(report_build_in_flight(&db_path, error))
            }
            outcome => outcome,
        }
    }

    /// Dispatches one confined, validated request to the operation that answers it.
    fn route(
        &self,
        request: &BlueprintRequest,
        context: &RequestContext,
        root: &Path,
        db_path: &Path,
        paging: &mut Option<(BlueprintRequest, String)>,
    ) -> Result<Value, BlueprintError> {
        match request.method {
            Operation::Doctor => doctor(request, root),
            Operation::Repair => repair(request, root),
            Operation::Build | Operation::Refresh => {
                refresh_publish(request, context, root, db_path)
            }
            Operation::Status | Operation::DbStatus => status(request, context, root, db_path)
                .and_then(|value| bounded_status_response(request, value)),
            Operation::Embed => {
                let (generation, _) = load_current_shared(db_path)?;
                ensure_generation(request, &generation)?;
                let dense =
                    crate::hybrid_task::request_dense(Arc::clone(&generation), None, 0, context);
                Ok(
                    json!({"schemaVersion":1,"generationId":generation.generation_id,
                    "state":if dense.omissions.is_empty(){"complete"}else{"partial"},
                    "units":dense.units,"embedded":dense.embedded,"omissions":dense.omissions}),
                )
            }
            Operation::FindingsGet
            | Operation::FindingsExplain
            | Operation::FindingsEvidencePack
            | Operation::FindingsBaselineCapture
            | Operation::FindingsBaselineList
            | Operation::FindingsSarif => {
                // Findings are a projection over the same persisted native
                // generation used by query operations. Keep this dispatch in
                // the native owner so installed CLI callers cannot fall back
                // to a second JS detector or an unpinned live scan.
                let generation = load_stored_generation_bounded(db_path)?;
                let state_dir = crate::graph_dir::findings_baselines_dir(root);
                // Findings describe the indexed files: the answer says when the files moved on.
                let indexed: HashSet<String> = generation
                    .nodes
                    .iter()
                    .filter(|node| node.get("kind").and_then(Value::as_str) == Some("file"))
                    .filter_map(|node| node.get("path").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect();
                let receipt = generation_freshness_receipt(
                    root,
                    generation.generation_id().unwrap_or(""),
                    generation.source_observation.as_ref(),
                    Some(&|path: &str| indexed.contains(path)),
                    FreshnessObservation::LiveBounded(context.deadline.remaining()),
                );
                let mut request = request.clone();
                if receipt.get("freshness").and_then(Value::as_str) != Some("fresh") {
                    if !request.input.is_object() {
                        request.input = json!({});
                    }
                    request.input["stale"] = json!(true);
                }
                crate::findings::execute_findings(&generation, &request, context, &state_dir)
            }
            Operation::DocumentTruth => {
                // Ported from blueprint/src/lib/application/service.mjs
                // `documentTruth` (lane LIB5). Claims/edges/supersession are
                // relational store rows the GraphGeneration query path does
                // not carry, so this reads store::Generation directly, the
                // same pattern FindingsGet uses above.
                let generation = load_stored_generation_bounded(db_path)?;
                crate::lib_application_document_truth::execute_document_truth(&generation, request)
            }
            Operation::SnapshotGet => {
                let connection = store::open_store_read_only(db_path).map_err(store_error)?;
                let name = request
                    .input
                    .get("snapshot")
                    .or_else(|| request.input.get("node"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| BlueprintError::missing("input.snapshot"))?;
                let (generation_id, snapshot) = {
                    // Only the generation id is needed: read the envelope, never the rows (#635).
                    let generation = store::read_generation_envelope(&connection)
                        .map_err(store_error)?
                        .ok_or_else(|| {
                            BlueprintError::new(
                                "blueprint_store_missing",
                                "no persisted Blueprint generation exists",
                            )
                        })?;
                    refuse_build_seed(db_path, generation.source_observation.as_ref())?;
                    (
                        generation.generation_id().unwrap_or("").to_owned(),
                        crate::lib_application_snapshots::get_snapshot(&connection, name)?,
                    )
                };
                Ok(json!({"schemaVersion": 1, "generationId": generation_id, "snapshot": snapshot}))
            }
            Operation::SnapshotList => {
                let connection = store::open_store_read_only(db_path).map_err(store_error)?;
                // Only the generation id is needed: read the envelope, never the rows (#635).
                let generation = store::read_generation_envelope(&connection)
                    .map_err(store_error)?
                    .ok_or_else(|| {
                        BlueprintError::new(
                            "blueprint_store_missing",
                            "no persisted Blueprint generation exists",
                        )
                    })?;
                refuse_build_seed(db_path, generation.source_observation.as_ref())?;
                let generation_id = generation.generation_id().unwrap_or("").to_owned();
                let snapshots = crate::lib_application_snapshots::list_snapshots(&connection)?;
                Ok(
                    json!({"schemaVersion": 1, "generationId": generation_id, "snapshots": snapshots}),
                )
            }
            Operation::Changes => {
                let connection = store::open_store_read_only(db_path).map_err(store_error)?;
                // Only the generation id is needed: read the envelope, never the rows (#635).
                let generation = store::read_generation_envelope(&connection)
                    .map_err(store_error)?
                    .ok_or_else(|| {
                        BlueprintError::new(
                            "blueprint_store_missing",
                            "no persisted Blueprint generation exists",
                        )
                    })?;
                refuse_build_seed(db_path, generation.source_observation.as_ref())?;
                let generation_id = generation.generation_id().unwrap_or("").to_owned();
                let limit = request
                    .input
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(100);
                let snapshot = request.input.get("snapshot").and_then(Value::as_str);
                let since_generation = request.input.get("sinceGeneration").and_then(Value::as_str);
                let treeish = request.input.get("treeish");
                let head = request
                    .input
                    .get("head")
                    .and_then(Value::as_str)
                    .unwrap_or("HEAD");
                let treeish_pair = match treeish {
                    Some(Value::String(base)) => Some((base.as_str(), head)),
                    Some(Value::Object(map)) => {
                        let base = map
                            .get("base")
                            .or_else(|| map.get("from"))
                            .and_then(Value::as_str);
                        let treeish_head = map
                            .get("head")
                            .or_else(|| map.get("to"))
                            .and_then(Value::as_str)
                            .unwrap_or(head);
                        base.map(|b| (b, treeish_head))
                    }
                    _ => None,
                };
                let mut result = crate::lib_application_snapshots::changes_since_reference(
                    &connection,
                    root,
                    snapshot,
                    since_generation,
                    treeish_pair,
                    limit,
                )?;
                if let Value::Object(object) = &mut result {
                    object.insert("generationId".into(), json!(generation_id));
                }
                Ok(result)
            }
            Operation::Federate => crate::lib_application_federate::execute_federate_within(
                request,
                &context.cancellation,
                Some(context.deadline),
            ),
            Operation::Architecture
                if request.input.get("view").and_then(Value::as_str) == Some("changes") =>
            {
                architecture_changes(request, context, root, db_path)
            }
            Operation::Search
            | Operation::Resolve
            | Operation::Recall
            | Operation::Expand
            | Operation::Impact
            | Operation::Path
            | Operation::Architecture
            | Operation::Neighborhood
            | Operation::Traverse => {
                let indexed = crate::indexed_read::load(db_path, request, context)?;
                refuse_build_seed(db_path, indexed.observation.as_ref())?;
                let indexed_note = crate::indexed_read::note(&indexed);
                let source_observation = indexed.observation.clone();
                let indexed_paths = indexed.indexed_paths;
                let files_indexed = indexed.files_indexed;
                let generation = Arc::new(indexed.generation);
                ensure_generation(request, &generation)?;
                // #554: a search answers with the page its scan reaches inside its deadline, so it
                // does not fail here on an expired deadline (see `query::search`).
                if request.method != Operation::Search {
                    context.check()?;
                }
                // The freshness receipt compares the sealed basis against a
                // bounded live VCS observation; stale paths are confined to
                // files this generation actually indexed.
                let receipt = generation_freshness_receipt(
                    root,
                    &generation.generation_id,
                    source_observation.as_ref(),
                    Some(&|path: &str| indexed_paths.contains(path)),
                    FreshnessObservation::LiveBounded(context.deadline.remaining()),
                );
                crate::answer_label::note_coverage(crate::answer_label::CoverageNote {
                    files_indexed,
                    complete: generation.complete,
                    truncation_reasons: generation.truncation_reasons.clone(),
                });
                let fresh = receipt.get("freshness").and_then(Value::as_str) == Some("fresh");
                if request.method == Operation::Neighborhood
                    && !fresh
                    && request.input.get("allowStale").and_then(Value::as_bool) == Some(false)
                {
                    let mut error = BlueprintError::new(
                        "stale_blocked",
                        "Blueprint freshness barrier did not catch up; pass allowStale to accept a stale neighborhood",
                    );
                    error.details = Some(Box::new(json!({"receipt": receipt})));
                    return Err(error);
                }
                let overlay = (!fresh
                    && receipt.get("freshness").and_then(Value::as_str)
                        == Some("changed_since_generation")
                    && request.input.get("overlay").and_then(Value::as_bool) != Some(false)
                    && !matches!(request.method, Operation::Traverse))
                .then(|| crate::live_overlay::query_overlay(root));
                let mut effective_request = request.clone();
                apply_freshness_suppression(&mut effective_request, &receipt);
                let attach_reserve = if matches!(
                    request.method,
                    Operation::Search | Operation::Impact | Operation::Expand
                ) {
                    let bound = request
                        .input
                        .get("maxBytes")
                        .and_then(Value::as_u64)
                        .map_or(context.bounds.max_response_bytes, |bytes| bytes as usize);
                    let scope = crate::analysis_scope::scope_value(root, db_path);
                    // What the engine attaches after the fit: the scope, plus the label, timing
                    // and inventory receipts, measured at about 900 bytes together.
                    (serde_json::to_vec(&scope).map_or(0, |bytes| bytes.len()) + 1024)
                        .min(bound / 2)
                } else {
                    0
                };
                if matches!(request.method, Operation::Impact | Operation::Expand)
                    && effective_request.input.is_object()
                {
                    let bound = request
                        .input
                        .get("maxBytes")
                        .and_then(Value::as_u64)
                        .map_or(context.bounds.max_response_bytes, |bytes| bytes as usize);
                    effective_request.input["maxBytes"] =
                        json!(bound.saturating_sub(attach_reserve));
                }
                if request.method == Operation::Search && effective_request.input.is_object() {
                    let carried: usize = [
                        ("freshnessReceipt", Some(&receipt)),
                        ("indexedRead", Some(&indexed_note)),
                        ("sourceObservation", source_observation.as_ref()),
                        ("overlay", overlay.as_ref()),
                    ]
                    .into_iter()
                    .filter_map(|(key, value)| Some((key, value?)))
                    .map(|(key, value)| {
                        serde_json::to_vec(value).map_or(0, |bytes| bytes.len()) + key.len() + 4
                    })
                    .sum();
                    let bound = request
                        .input
                        .get("maxBytes")
                        .and_then(Value::as_u64)
                        .map_or(context.bounds.max_response_bytes, |bytes| bytes as usize);
                    // Never under half the bound: a starved scan would pass over candidates
                    // as too large. What is carried is cut instead.
                    effective_request.input["maxBytes"] = json!(bound
                        .saturating_sub(carried + attach_reserve)
                        .max(bound / 2));
                }
                if matches!(
                    request.method,
                    Operation::Neighborhood | Operation::Traverse
                ) {
                    if !effective_request.input.is_object() {
                        effective_request.input = json!({});
                    }
                    effective_request.input["receiptId"] =
                        json!(format!("generation-readonly-{}", generation.generation_id));
                    effective_request.input["sourceState"] =
                        json!(if fresh { "clean" } else { "stale" });
                    effective_request.input["dirtyFileCount"] = receipt
                        .pointer("/staleSources/pathsCount")
                        .cloned()
                        .or_else(|| {
                            receipt
                                .pointer("/staleSources/paths")
                                .and_then(Value::as_array)
                                .map(|paths| json!(paths.len()))
                        })
                        .unwrap_or_else(|| json!(0));
                }
                let dense = if request.method == Operation::Recall {
                    Some(crate::hybrid_task::request_dense(
                        Arc::clone(&generation),
                        Some(query::recall_task(&effective_request).to_owned()),
                        context.bounds.max_candidates,
                        context,
                    ))
                } else {
                    None
                };
                let mut result = query::execute_query_with_dense(
                    &generation,
                    &effective_request,
                    context,
                    dense,
                )?;
                if request.method == Operation::Architecture {
                    fill_orientation_sections(&mut result, &generation, root, db_path);
                }
                if request.method == Operation::Neighborhood && !fresh {
                    if let Value::Object(object) = &mut result {
                        object.insert("stale".into(), json!(true));
                    }
                }
                if let Some(overlay) = overlay {
                    if let Value::Object(object) = &mut result {
                        object.insert("overlay".into(), overlay);
                    }
                }
                if let Some(observation) = source_observation {
                    if let Value::Object(object) = &mut result {
                        object.insert("sourceObservation".into(), observation);
                    }
                }
                if let Value::Object(object) = &mut result {
                    object.insert("freshnessReceipt".into(), receipt);
                    object.insert("indexedRead".into(), indexed_note);
                }
                // The query fitted its body before these receipts were added;
                // without a re-fit the wrapped response exceeds its bound and
                // the whole answer is rejected as `blueprint_oversized`.
                if matches!(request.method, Operation::Impact | Operation::Expand) {
                    // Paged by the caller, once the receipts it attaches can be measured.
                    *paging = Some((effective_request, generation.generation_id.clone()));
                } else {
                    query::fit_to_request_bounds(&mut result, request, context);
                }
                if request.method != Operation::Search {
                    context.check()?;
                }
                Ok(result)
            }
            Operation::FreshnessObserve
            | Operation::FreshnessBarrier
            | Operation::FreshnessReconcile
            | Operation::FreshnessOverlay => {
                crate::freshness_barrier::execute(request, context, root, db_path)
            }
            Operation::Phase2Plan | Operation::Phase2Verify | Operation::Phase2Seal => {
                crate::incremental_phase2::execute(request, context, root, db_path)
            }
            Operation::DbOpen | Operation::DbMigrate => {
                crate::store_ops::execute(request, context, root, db_path)
            }
            Operation::Export => export_html_map(request, context, db_path),
        }
    }
}

/// Build or refresh the published generation: a missing, incompatible or corrupt store is rebuilt, an
/// unchanged one answers from its envelope, and anything else is refreshed incrementally. The
/// answer carries the document projection of the published generation.
pub(crate) fn refresh_publish(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    // A rebuilt or refreshed store leaves any cached copy of the old generation
    // unreachable; drop it on every exit so it is never held until the next query.
    let _evict = EvictCachedGeneration(db_path);
    record_abandoned_constructions(root);
    if request.generation.is_some()
        || request
            .input
            .get("generation")
            .and_then(Value::as_str)
            .is_some()
    {
        // The stored identity is in the envelope; never load the graph for it (#635).
        let stored = RefreshView::open(db_path)?.envelope()?;
        ensure_generation_id(request, &stored.generation_id)?;
    }
    let outcome = match verified_construction_reason(db_path)? {
        Some(_) => build_and_publish(request, context, root, db_path),
        None => match unchanged_generation_response(request, root, db_path)? {
            Some(unchanged) => Ok(unchanged),
            None => incremental_refresh_with_repair(request, context, root, db_path),
        },
    };
    let mut value = outcome?;
    // Claims, joins and supersession are derived from the generation just published (or
    // left unchanged), so they are projected here and never lag the graph.
    let projection = ensure_document_projection(root, db_path, context);
    if let Value::Object(object) = &mut value {
        object.insert("documentProjection".into(), projection);
    }
    Ok(value)
}

fn confined_root(
    request: &BlueprintRequest,
    context: &RequestContext,
) -> Result<PathBuf, BlueprintError> {
    let requested = request
        .input
        .get("repoRoot")
        .and_then(Value::as_str)
        .ok_or_else(|| BlueprintError::missing("input.repoRoot"))?;
    let scoped = canonical_root(&context.scope.repo_root).map_err(|_| {
        BlueprintError::new(
            "root_escape",
            "repository root is unavailable or escapes its scope",
        )
    })?;
    let requested_root = canonical_root(Path::new(requested)).map_err(|_| {
        BlueprintError::new(
            "root_escape",
            "repository root is unavailable or escapes its scope",
        )
    })?;
    if scoped != requested_root {
        return Err(BlueprintError::new(
            "root_escape",
            "request repository root does not match canonical request scope",
        ));
    }
    Ok(scoped)
}

fn check_paths(request: &BlueprintRequest, root: &Path) -> Result<(), BlueprintError> {
    if let Some(paths) = request.input.get("paths").and_then(Value::as_array) {
        for raw in paths.iter().filter_map(Value::as_str) {
            let path = Path::new(raw);
            let candidate = if path.is_absolute() {
                path.to_path_buf()
            } else {
                root.join(path)
            };
            is_confined_path(root, &candidate, true).map_err(|_| {
                BlueprintError::new(
                    "root_escape",
                    "request path escapes canonical repository root",
                )
            })?;
        }
    }
    Ok(())
}

fn store_path(root: &Path) -> PathBuf {
    crate::graph_dir::graph_db_path(root)
}

/// What a refresh was asked to apply. A watcher or explicit caller names the paths; a startup or
/// Build/Refresh with none discovers them by comparing a digest-only scan with the stored hashes.
enum Change {
    Explicit(Vec<Value>),
    Discovered {
        paths: Vec<String>,
        files: Vec<graph::FileRecord>,
        /// Paths whose facts are derived again whatever their content hash: the re-derive set of
        /// a change that re-resolves unchanged files. The store never skips them as unchanged.
        repair: HashSet<String>,
    },
}

/// Phase progress lines for a refresh, one per completed phase.
struct PhaseLog<'a> {
    request: &'a BlueprintRequest,
    started: Instant,
}

impl<'a> PhaseLog<'a> {
    fn new(request: &'a BlueprintRequest) -> Self {
        Self {
            request,
            started: Instant::now(),
        }
    }

    fn mark(&self, name: &str, detail: u64) {
        stderr_line!(
            "{}",
            json!({"event":"blueprint_incremental_phase","requestId":self.request.request_id,"phase":name,"elapsedMs":self.started.elapsed().as_millis(),"detail":detail})
        );
    }
}

/// Marks the unbounded no-op response whose live Git observation is read after the refresh guard
/// is released (see `complete_deferred_observation`).
const DEFERRED_OBSERVATION: &str = "deferredSourceObservation";

/// More unread entries than this are not named in a response; `scope.skipped.unreadable` counts all.
const MAX_UNREAD_PATHS: usize = 64;

/// Changed paths and the post-change file set after HEAD moved, from Git alone (02.4). `None`
/// when the indexed revision is unknown or unchanged, or Git cannot answer completely; the caller
/// then runs full discovery. Unchanged files stay identity records; only the changed paths that
/// the walk would admit are read.
type HeadMoveDelta = (Vec<String>, Vec<graph::FileRecord>);

/// How one partial refresh applies its deltas.
#[derive(Clone, Copy)]
enum RefreshMode<'a> {
    /// Its own transaction: committed when the refresh finishes.
    Whole,
    /// One batch of a staged refresh: written into the stage's open transaction, published by the
    /// stage's single commit, and reading through the stage's connection so it sees earlier batches.
    Staged(&'a Stage),
}

/// The open transaction a staged refresh writes every batch into (work order 02.3). Readers see
/// the previous generation, labelled `pending` through the `staged_refresh_pending` record, until
/// [`Stage::publish`] commits; dropping a stage that was not published rolls everything back.
struct Stage {
    conn: Rc<rightkit_db::rusqlite::Connection>,
    published: Cell<bool>,
    deferred: Cell<usize>,
    invalidated: RefCell<Vec<String>>,
    /// The stage began on a batched build's seed: its commit also seals the generation complete.
    seals_build: bool,
    /// Each batch leaves what it wrote in `captured`, for the refresh's saved progress.
    capture: Cell<bool>,
    captured: RefCell<Option<crate::refresh_progress::BatchOutput>>,
}

impl Stage {
    fn begin(db_path: &Path) -> Result<Self, BlueprintError> {
        let conn = open_store(db_path)?;
        conn.set_prepared_statement_cache_capacity(128);
        conn.execute_batch("BEGIN IMMEDIATE")
            .map_err(|error| store_error(StoreError::Sqlite(error)))?;
        let seals_build = is_build_seed(
            crate::store_delta::read_source_observation(&conn)
                .map_err(|error| store_error(StoreError::Sqlite(error)))?
                .as_ref(),
        );
        Ok(Self {
            conn: Rc::new(conn),
            published: Cell::new(false),
            deferred: Cell::new(0),
            invalidated: RefCell::new(Vec::new()),
            seals_build,
            capture: Cell::new(false),
            captured: RefCell::new(None),
        })
    }

    fn view(&self) -> RefreshView {
        RefreshView::over(Rc::clone(&self.conn))
    }

    /// Clear the staged label and commit, publishing every staged batch at once.
    fn publish(&self) -> Result<(), BlueprintError> {
        crate::store_delta::clear_staged_refresh(&self.conn)
            .map_err(|error| store_error(StoreError::Sqlite(error)))?;
        if self.seals_build {
            seal_build_complete(&self.conn)?;
        }
        self.conn
            .execute_batch("COMMIT")
            .map_err(|error| store_error(StoreError::Sqlite(error)))?;
        self.published.set(true);
        Ok(())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.published.get() {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
    }
}

/// Rows a file that is not in the store yet is expected to add; sizes the batches of a build that
/// has no stored rows to count (#635).
const NEW_FILE_ROW_ESTIMATE: u64 = 100;

/// Bytes one batch of a batched build may materialise, a share of the full-build budget small
/// enough for a repository of about 1.5M rows to build inside a 1 GiB footprint (#635).
const BUILD_BATCH_BUDGET_BYTES: u64 = 96 * 1024 * 1024;

thread_local! {
    static BUILD_BATCH_IN_FORCE: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Environment variable that lowers the bytes one partial refresh or refresh batch may materialise
/// below `PARTIAL_REFRESH_BYTE_BUDGET`, so a test can force the staged batches of a large-delta
/// refresh with a small repository. A larger value, or one that is not a number, is ignored.
pub const REFRESH_BATCH_BYTES_ENV: &str = "RIGHTKIT_REPO_GRAPH_REFRESH_BATCH_BYTES";

/// Holds the batched-build budget on this thread until dropped.
struct BatchedBuildBudget;

impl BatchedBuildBudget {
    fn set() -> Self {
        BUILD_BATCH_IN_FORCE.with(|cell| cell.set(Some(BUILD_BATCH_BUDGET_BYTES)));
        Self
    }
}

impl Drop for BatchedBuildBudget {
    fn drop(&mut self) {
        BUILD_BATCH_IN_FORCE.with(|cell| cell.set(None));
    }
}

/// The lease a refresh holds and the attempt it records.
struct RefreshRun<'a> {
    trace: &'a ConstructionTrace,
    attempt: &'a crate::refresh_progress::Attempt,
}

/// The batches of one large delta of a leased, resumable and recorded run.
struct RefreshDelta {
    files: Vec<graph::FileRecord>,
    changed: Vec<String>,
    repair: HashSet<String>,
}

/// What a published refresh reports.
struct Published {
    /// Dependents left for the repair batches.
    deferred: usize,
    /// Paths the refresh rewrote.
    invalidated: Vec<String>,
    /// Files it left as they were.
    reused: usize,
}

/// What a refresh observed of the source before it staged: the git observation and the plan digest.
type RefreshFingerprint = (
    Option<crate::git_source_observation::GitSourceObservation>,
    String,
);

/// The saved progress a refresh resumes from and extends, with the source observation its reused
/// batches are sealed with.
struct Resume {
    progress: crate::refresh_progress::Progress,
    observation: Option<crate::git_source_observation::GitSourceObservation>,
}

/// Stage every batch in one transaction and publish it with one commit. With `run` set, a batch
/// whose saved progress still applies is written again from it, and every batch computed here is
/// saved; the saved progress is deleted once the commit has landed.
struct StagePlan<'a, 'l, 'r> {
    files: &'a [graph::FileRecord],
    batches: Vec<Vec<String>>,
    batch_rows: &'a [u64],
    repair: &'a HashSet<String>,
    log: &'a PhaseLog<'l>,
    run: &'a RefreshRun<'r>,
    fingerprint: RefreshFingerprint,
}

/// What a Rust file must spell before a manifest can change how it resolves: a `use`, `extern
/// crate` or `mod` item (`resolve_rust_all` reads `RustCrates` only for the first two), a `crate`
/// path, an `include` of another file, or a mention of Cargo. Matched on the raw bytes, so a
/// comment or a longer word counts too: the check errs toward deriving again.
const MANIFEST_NEEDLES: [&[u8]; 7] = [
    b"use", b"extern", b"mod", b"crate", b"include", b"Cargo", b"CARGO",
];

/// Largest number of dependents one repair batch rewrites (bogusyogi/rightkit#2014).
const DEPENDENT_REPAIR_BATCH_MAX_FILES: usize = 256;

/// Whose source clock and observation a repair batch writes; see `repair_pending_dependents`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepairStamp {
    Request,
    Stored,
}

/// The stored and post-event path sets of an explicit event and the identity records of the
/// post-event files: observed records for the event's paths, path-only records for the rest (a
/// build-config file also carries its hash, which the config digest reads). A record with no hash
/// gets its stored one when a batch rewrites its file. Built only where an event is handed to
/// the batches whole (a rename that cannot be one delta, a delta too large for one refresh); a
/// refresh that applies one delta asks the stored file set through `StoredFiles` instead.
type ExplicitIdentityDelta = (HashSet<String>, HashSet<String>, Vec<graph::FileRecord>);

/// The status digest of the observation a whole-graph build stages until its observed seal
/// replaces it in the commit that publishes the generation.
const WHOLE_GRAPH_PENDING_DIGEST: &str = "whole-graph-build-pending";

/// Files a tree needs before its build is applied in bounded batches instead of one whole graph.
const BATCHED_BUILD_MIN_FILES: usize = 4_000;

/// What a published build reports about its generation.
struct BuildSummary {
    state: &'static str,
    source_hash: String,
    complete: bool,
    truncation_reasons: Value,
    nodes: u64,
    edges: u64,
    files: u64,
    observation: Value,
}

/// Record the finished build, generate the opt-in docs and answer. Shared by the whole-graph build
/// and the batched build of a large tree.
struct BuiltGeneration<'a> {
    generation_id: &'a str,
    quarantined_to: Option<&'a Path>,
    summary: BuildSummary,
}

/// One construction's identity in `full-constructions.jsonl`: its rows share the id, and the stage
/// and elapsed time are what a failed row reports. It also holds the repository's build lease for
/// as long as the construction runs, so a CLI and a resident process never build one repository at
/// once; the lease is released when the trace drops, and taken over when its holder died.
struct ConstructionTrace {
    id: String,
    started: Instant,
    stage: Cell<&'static str>,
    quarantined_to: RefCell<Option<PathBuf>>,
    receipts: RefCell<Option<PathBuf>>,
    lease: RefCell<Option<rightkit_fs::Lease>>,
}
/// A build lease is judged stale when its holder is confirmed dead, so the TTL only bounds a holder
/// that stays alive but never finishes.
const BUILD_LEASE_TTL: Duration = Duration::from_secs(12 * 60 * 60);
const BUILD_LEASE_POLL: Duration = Duration::from_millis(100);
/// The build lease's file, beside the repository's `graph.db`.
const CONSTRUCTION_LEASE_FILE: &str = "construction.lease";

impl ConstructionTrace {
    fn begin() -> Self {
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            id: format!("{}-{}-{sequence}", std::process::id(), now_unix_ms()),
            started: Instant::now(),
            stage: Cell::new("scan"),
            quarantined_to: RefCell::new(None),
            receipts: RefCell::new(None),
            lease: RefCell::new(None),
        }
    }
    /// Takes the repository's build lease, waiting for a live holder until the request's own
    /// deadline, or until the request is cancelled. Taking it twice in one construction is a no-op.
    fn hold_build_lease(
        &self,
        root: &Path,
        request: &BlueprintRequest,
        context: &RequestContext,
    ) -> Result<(), BlueprintError> {
        if self.lease.borrow().is_some() {
            return Ok(());
        }
        let dir = crate::graph_dir::graph_dir(root);
        fs::create_dir_all(&dir).map_err(lease_failed)?;
        let path = dir.join(CONSTRUCTION_LEASE_FILE);
        let options = construction_lease_options();
        let give_up = self.started + Duration::from_millis(request.deadline_ms);
        loop {
            match rightkit_fs::Lease::try_acquire(&path, &options) {
                Ok(rightkit_fs::Acquire::Acquired(lease)) => {
                    *self.lease.borrow_mut() = Some(lease);
                    return Ok(());
                }
                Ok(rightkit_fs::Acquire::Held(holder)) => {
                    if Instant::now() >= give_up {
                        return Err(construction_in_progress(&holder));
                    }
                    match context.check() {
                        Err(error) if error.code == BlueprintError::cancelled().code => {
                            return Err(error)
                        }
                        Err(_) => return Err(construction_in_progress(&holder)),
                        Ok(()) => {}
                    }
                }
                Err(error) if error.kind() == Some(std::io::ErrorKind::WouldBlock) => {}
                Err(error) => return Err(lease_failed(error)),
            }
            std::thread::sleep(BUILD_LEASE_POLL);
        }
    }
    /// Records the stage this construction has reached. The row is durable, so a process that dies
    /// mid-stage leaves its last stage and the time it was last seen alive on disk, and the lease
    /// heartbeat is refreshed.
    fn stage(&self, stage: &'static str) {
        self.stage.set(stage);
        if let Some(lease) = self.lease.borrow_mut().as_mut() {
            let _ = lease.renew();
        }
        let receipts = self.receipts.borrow();
        if let Some(path) = receipts.as_ref() {
            let _ = append_construction_row(
                path,
                &json!({
                    "schemaVersion":1,"phase":"progress","constructionId":self.id,
                    "pid":std::process::id(),"stage":stage,"atUnixMs":now_unix_ms(),
                }),
            );
        }
    }
    /// Refreshes the lease heartbeat. A lease another process has taken over stops the run.
    fn heartbeat(&self) -> Result<(), BlueprintError> {
        match self.lease.borrow_mut().as_mut() {
            Some(lease) => match lease.renew() {
                Err(error) if error.kind() != Some(std::io::ErrorKind::WouldBlock) => {
                    Err(lease_failed(error))
                }
                _ => Ok(()),
            },
            None => Ok(()),
        }
    }
    fn quarantined(&self, path: Option<&Path>) {
        *self.quarantined_to.borrow_mut() = path.map(Path::to_path_buf);
    }
}

/// Constructions whose rows `full-constructions.jsonl` keeps.
const CONSTRUCTION_RECEIPTS_KEPT: usize = 100;

struct ConstructionEvent<'a> {
    phase: &'a str,
    generation: Option<&'a str>,
    quarantined_to: Option<&'a Path>,
    error: Option<&'a BlueprintError>,
}

/// Longest a status call spends observing the worktree. Status must answer at once (a
/// constant-time read of the envelope plus this bounded probe), whatever the repository or the
/// resident is doing.
const STATUS_LIVE_OBSERVATION_BUDGET: Duration = Duration::from_millis(750);

/// How a freshness read observes current VCS state. `Sealed` reads the
/// persisted generation basis only — no git spawn at all; the verdict
/// resolves `unavailable` and an authoritative caller (e.g. a resident
/// watcher) must overlay its own observation state. `LiveBounded` runs the
/// staged observation under the caller's remaining request budget: a cheap
/// HEAD read first, the worktree fingerprint only under what remains, and
/// changed-path enumeration only inside the same deadline. Incomplete
/// observation produces honest `unavailable`/whole-generation suppression,
/// never a guessed `fresh`.
pub(crate) enum FreshnessObservation {
    Sealed,
    LiveBounded(Duration),
}

/// Post-delta response state without re-materialising graph rows. The delta
/// apply already reseals `generation.manifest` (identity, counts, digests),
/// so the bounded response only needs the envelope plus a files count.
struct PostApplyStatus {
    generation_id: String,
    source_hash: String,
    complete: bool,
    truncation_reasons: Value,
    nodes: u64,
    edges: u64,
    files: u64,
    source_observation: Value,
}

/// Most stored rows a whole-graph read may materialise: half the membrane footprint cap at
/// `ESTIMATED_BYTES_PER_ROW` (`crate::memory::MAX_WHOLE_GRAPH_READ_ROWS`), so an admitted read
/// cannot by itself pass the cap. The routine verbs (search, resolve, recall, expand, impact, path,
/// architecture, neighborhood, traverse) never reach it: they read only their own rows through
/// `indexed_read`, so a large repository stays searchable. What does reach it needs every row
/// (embed, the map export, the freshness overlay, graph views, findings, document truth, the rules
/// baseline); above the budget each answers a typed refusal instead of passing the resident memory
/// ceiling (#635). A whole-graph build has the same budget, `FULL_GRAPH_BYTE_BUDGET`, and builds in
/// batches above it.
const MAX_QUERY_LOAD_ROWS: u64 = crate::memory::MAX_WHOLE_GRAPH_READ_ROWS;

/// Read-only queries reuse the materialised generation while the sealed
/// envelope is unchanged. Loading every node and edge from SQLite costs
/// seconds on a large repository; the envelope read that validates the cache
/// costs microseconds. Envelope and rows are written in one transaction, so an
/// equal envelope means equal rows.
type CachedGeneration = (
    store::GenerationEnvelope,
    Arc<GraphGeneration>,
    Option<Value>,
    Instant,
);
const GENERATION_CACHE_SWEEP: Duration = Duration::from_secs(15);

/// Drops the cached generation of one store when a build or refresh exits, however it exits, and
/// returns the freed pages to the OS.
struct EvictCachedGeneration<'a>(&'a Path);

impl Drop for EvictCachedGeneration<'_> {
    fn drop(&mut self) {
        let evicted = match generation_cache().lock() {
            Ok(mut cache) => {
                let before = cache.len();
                cache.retain(|(cached_path, _)| cached_path != self.0);
                cache.len() != before
            }
            Err(_) => false,
        };
        if evicted {
            crate::memory::release_unused_memory();
        }
    }
}

type TransientGeneration = (
    PathBuf,
    store::GenerationEnvelope,
    std::sync::Weak<GraphGeneration>,
    Option<Value>,
);

const TRANSIENT_RELEASE_WAIT: Duration = Duration::from_secs(20);

mod incremental;
use incremental::*;
mod repair;
use repair::*;
mod construction;
pub(crate) use construction::refuse_build_seed;
use construction::*;
mod responses;
pub(crate) use responses::generation_freshness_receipt;
use responses::*;
mod generations;
use generations::*;
pub(crate) use generations::{
    ensure_generation, graph_edge_from_store, graph_node_from_store, load_current_shared,
};
