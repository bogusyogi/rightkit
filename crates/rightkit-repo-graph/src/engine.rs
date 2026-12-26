//! Canonical in-process Blueprint operation.
//!
//! This is the single owner of repository graph construction, publication,
//! status, and generation-bound query dispatch.  It deliberately has no
//! resident-service or process dependency.

use crate::api::{BlueprintError, BlueprintOperation, BlueprintRequest, RequestContext};
use crate::delta_store::{self, ApplyOptions, EventKind, FactBatch, FileDelta};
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
                    error.details = Some(json!({"receipt": receipt}));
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

fn parse_event_kind(request: &BlueprintRequest) -> Option<EventKind> {
    let name = request
        .input
        .get("eventKind")
        .and_then(Value::as_str)
        .unwrap_or("modify")
        .to_ascii_lowercase();
    match name.as_str() {
        "create" => Some(EventKind::Create),
        "modify" | "changed" => Some(EventKind::Modify),
        "delete" => Some(EventKind::Delete),
        "repair" => Some(EventKind::Repair),
        "rename" => Some(EventKind::Rename),
        _ => None,
    }
}

fn request_source_clock(request: &BlueprintRequest) -> i64 {
    request
        .input
        .get("sourceClock")
        .and_then(Value::as_u64)
        .and_then(|clock| i64::try_from(clock).ok())
        .unwrap_or(0)
}

/// Paths whose stored content hash differs from the scanned one, or that exist on one side only.
fn digest_delta(stored: &[(String, String)], files: &[graph::FileRecord]) -> Vec<String> {
    let strip = |hash: &str| -> String { hash.strip_prefix("xxh128:").unwrap_or(hash).to_owned() };
    let before: HashMap<&str, String> = stored
        .iter()
        .map(|(path, hash)| (path.as_str(), strip(hash)))
        .collect();
    let after: HashMap<&str, String> = files
        .iter()
        .map(|file| (file.path.as_str(), strip(&file.content_hash)))
        .collect();
    let mut paths = before
        .keys()
        .chain(after.keys())
        .copied()
        .collect::<Vec<_>>();
    paths.sort_unstable();
    paths.dedup();
    paths
        .into_iter()
        .filter(|path| before.get(path) != after.get(path))
        .map(str::to_owned)
        .collect()
}

/// A stored file the walk may not read keeps what the graph knows of it. Dropping it would lose it
/// until its next edit, for the watcher saw no change.
fn keep_unread_files(root: &Path, stored: &[(String, String)], scan: &mut graph::ScanReport) {
    let kept: Vec<graph::FileRecord> = {
        let read: HashSet<&str> = scan.files.iter().map(|file| file.path.as_str()).collect();
        stored
            .iter()
            .filter(|(path, _)| !read.contains(path.as_str()) && scan.could_not_read(path))
            .map(|(path, hash)| identity_file_record(root, path, hash))
            .collect()
    };
    if !kept.is_empty() {
        scan.files.extend(kept);
        scan.files.sort_by(|a, b| a.path.cmp(&b.path));
    }
}

/// True for a file that is there and that this user may not read.
fn read_denied(path: &Path) -> bool {
    !path.is_dir() && fs::File::open(path).is_err_and(|error| crate::watch::refused(&error))
}

/// A file record that carries identity only: path and stored hash, no bytes.
fn identity_file_record(root: &Path, path: &str, digest: &str) -> graph::FileRecord {
    graph::FileRecord {
        absolute_path: root.join(path),
        path: path.to_owned(),
        bytes: Vec::new(),
        text: None,
        size: 0,
        semantic_content_hash: digest.to_owned(),
        content_hash: digest.to_owned(),
    }
}

fn identity_symbol_stub(
    id: String,
    name: String,
    path: String,
    labels: Vec<String>,
) -> crate::model::GraphNode {
    crate::model::GraphNode {
        id,
        kind: "symbol".into(),
        path: Some(path),
        name: Some(name),
        generation_id: String::new(),
        evidence: if labels.is_empty() {
            Vec::new()
        } else {
            vec![json!({ "labels": labels })]
        },
    }
}

fn identity_file_stub(path: &str) -> crate::model::GraphNode {
    crate::model::GraphNode {
        id: format!("file:{path}"),
        kind: "file".into(),
        path: Some(path.to_owned()),
        name: None,
        generation_id: String::new(),
        evidence: Vec::new(),
    }
}

/// Apply one change set by rebuilding only the changed files and the files that reference them.
/// The stored graph is read through path and edge indexes (`RefreshView`) and the delta is
/// written in one transaction; the whole generation is never materialised (#635). Untouched
/// source rows keep their content hashes and never pass through a provider.
fn incremental_refresh_with_repair(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let log = PhaseLog::new(request);
    // One refresh holds one bounded working set at a time, whichever repository it is for.
    let refresh = crate::memory::refresh_guard();
    let outcome = incremental_refresh_locked(request, context, root, db_path, &log);
    drop(refresh);
    match outcome {
        // An event that changed and persisted nothing leaves its live Git observation for here,
        // where no refresh working set is held, so it never queues unrelated refreshes behind Git.
        Ok(response) if response.get(DEFERRED_OBSERVATION).is_some() => {
            complete_deferred_observation(request, context, root, response)
        }
        other => other,
    }
}

/// Marks the unbounded no-op response whose live Git observation is read after the refresh guard
/// is released (see `complete_deferred_observation`).
const DEFERRED_OBSERVATION: &str = "deferredSourceObservation";

/// Fill the Git fields of a deferred no-op response with a fresh canonical observation, then bound
/// it. Nothing was persisted for this event, so the stored generation is the answer and only the
/// report of the live source state is read here. The deadline and cancellation are checked before
/// the Git command, and the seal time is taken after it, as the in-guard no-op response does.
fn complete_deferred_observation(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    mut response: Value,
) -> Result<Value, BlueprintError> {
    context.check()?;
    let observation =
        crate::git_source_observation::git_source_observation(&root.to_string_lossy());
    if let Value::Object(object) = &mut response {
        object.remove(DEFERRED_OBSERVATION);
        if let Some(Value::Object(sealed)) = object.get_mut("sourceObservation") {
            sealed.insert(
                "head".into(),
                json!(observation.as_ref().map(|value| value.head.clone())),
            );
            sealed.insert(
                "dirty".into(),
                json!(observation.as_ref().map(|value| value.dirty)),
            );
            sealed.insert(
                "statusDigest".into(),
                json!(observation
                    .as_ref()
                    .map(|value| value.status_digest.clone())),
            );
            sealed.insert("sealedAtUnixMs".into(), json!(now_unix_ms()));
        }
    }
    bounded_generation_response(request, response)
}

fn incremental_refresh_locked(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    log: &PhaseLog<'_>,
) -> Result<Value, BlueprintError> {
    let mut pending = request
        .input
        .get("paths")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let head_marker = pending
        .iter()
        .any(|path| path.as_str() == Some(".git/HEAD"));
    if head_marker {
        pending.clear();
    }
    let unsupported = |reason: &str| {
        let mut error = BlueprintError::new("blueprint_incremental_unsupported", reason);
        error.details =
            Some(json!({"preservedGeneration": true, "pendingChanges": pending.clone()}));
        error
    };
    context.check()?;
    // Dependents an earlier batched refresh left pending are repaired before anything new is
    // applied, so an interrupted run finishes what it committed (bogusyogi/rightkit#2014).
    if db_path.exists() {
        let mut resume_skipped = 0u64;
        repair_pending_dependents(
            request,
            context,
            root,
            db_path,
            RepairStamp::Stored,
            &mut resume_skipped,
        )?;
    }
    let mut view = RefreshView::open(db_path)?;
    if !view.staged_refresh_paths()?.is_empty() {
        // A staged refresh that did not finish rolled back with its transaction; only its label
        // is left, and the changes it carried are rediscovered below from the stored hashes.
        drop(view);
        clear_abandoned_staged_label(db_path)?;
        view = RefreshView::open(db_path)?;
    }
    let stored = view.envelope()?;
    if !stored.complete {
        return Err(unsupported("existing generation is incomplete"));
    }
    let (stored_nodes, stored_edges, stored_files) = view.counts()?;
    log.mark("load", stored_nodes.saturating_add(stored_edges));
    context.check()?;
    // Watcher and explicit callers already identify the changed paths. Keep
    // this path-scoped branch ahead of discovery so a known event never walks
    // the repository just to rediscover the event it supplied.
    // Discovery decides when the scan would leave out a named file the store holds.
    if !pending.is_empty() && !names_left_out_source(request, root, &view, &pending)? {
        return incremental_partial(
            request,
            context,
            root,
            db_path,
            view,
            stored,
            Change::Explicit(pending.clone()),
            RefreshMode::Whole,
        );
    }
    // HEAD moved (02.4): the changed paths come from `git diff` plus the dirty list, so a
    // commit of a few files never walks the tree. Full discovery below runs only when Git
    // cannot answer completely.
    if let Some((changed, files)) = head_move_delta(root, &stored, &view, context)? {
        if !changed.is_empty() {
            return incremental_partial(
                request,
                context,
                root,
                db_path,
                view,
                stored,
                Change::Discovered {
                    paths: changed,
                    files,
                    repair: HashSet::new(),
                },
                RefreshMode::Whole,
            );
        }
    }
    let mut scan = graph::scan_repository_digests_with_cancellation(
        root,
        &graph::ScanOptions::default(),
        &context.cancellation,
    )
    .map_err(|error| match error {
        graph::GraphError::Cancelled if context.cancellation.deadline_expired() => {
            BlueprintError::deadline()
        }
        graph::GraphError::Cancelled => BlueprintError::cancelled(),
        error => BlueprintError::new("blueprint_refresh_scan_failed", error.to_string()),
    })?;
    log.mark("scan", scan.files.len() as u64);
    store::write_scope_skips(db_path, &stored.generation_id, &scan.scope_skips)
        .map_err(store_error)?;
    if scan.traversal_truncated || scan.file_limit_reached {
        return Err(unsupported("change discovery is incomplete"));
    }
    let stored_hashes = view.file_hashes()?;
    keep_unread_files(root, &stored_hashes, &mut scan);
    // The event's own paths are named first: past the cap, the watcher is not told of the rest.
    let own: Vec<String> = pending
        .iter()
        .chain(request.input.get("renameTo"))
        .filter_map(Value::as_str)
        .map(graph::normalize_path)
        .collect();
    let mut unread: Vec<&str> = scan.unread().collect();
    unread.sort_by_key(|entry| {
        !own.iter()
            .any(|path| graph::at_or_under(path, entry) || graph::at_or_under(entry, path))
    });
    let unread: Vec<String> = unread
        .into_iter()
        .take(MAX_UNREAD_PATHS)
        .map(str::to_owned)
        .collect();
    let changed = digest_delta(&stored_hashes, &scan.files);
    if parse_event_kind(request).is_none() {
        return Err(unsupported("event kind lacks incremental implementation"));
    }
    if !changed.is_empty() {
        return incremental_partial(
            request,
            context,
            root,
            db_path,
            view,
            stored,
            Change::Discovered {
                paths: changed,
                files: scan.files,
                repair: HashSet::new(),
            },
            RefreshMode::Whole,
        )
        .map(|response| with_unread_paths(request, response, &unread));
    }
    let observation = crate::git_source_observation::git_source_observation(
        &root.to_string_lossy(),
    )
    .map(|value| {
        json!({
            "sourceClock": request.input.get("sourceClock"),
            "eventKind": request.input.get("eventKind"),
            "paths": request.input.get("paths"),
            "head": value.head,
            "dirty": value.dirty,
            "statusDigest": value.status_digest,
            "sealedAtUnixMs": now_unix_ms(),
        })
    });
    let metadata_changed = observation.as_ref().is_some_and(|live| {
        stored
            .observation
            .as_ref()
            .map(|sealed| {
                sealed.get("head") != live.get("head")
                    || sealed.get("dirty") != live.get("dirty")
                    || sealed.get("statusDigest") != live.get("statusDigest")
            })
            .unwrap_or(true)
    });
    if !metadata_changed {
        return bounded_generation_response(
            request,
            json!({
                "schemaVersion":1,"operation":request.method.as_str(),"state":"fresh","refreshMode":"incremental_noop",
                "generationId":stored.generation_id,"repoRoot":root.to_string_lossy(),"storePath":db_path.to_string_lossy(),
                "sourceHash":stored.source_hash,"complete":stored.complete,"truncationReasons":stored.truncation_reasons,
                "counts":{"nodes":stored_nodes,"edges":stored_edges,"files":stored_files},
                "sourceObservation":stored.observation.clone().unwrap_or(Value::Null)
            }),
        )
        .map(|response| with_unread_paths(request, response, &unread));
    }
    let observation =
        observation.ok_or_else(|| unsupported("git source observation unavailable"))?;
    drop(view);
    let mut connection = open_store(db_path)?;
    delta_store::apply_source_observation(
        &mut connection,
        &observation,
        request_source_clock(request),
    )
    .map_err(|error| delta_error(context, error))?;
    let status = post_apply_status(db_path)?;
    bounded_generation_response(
        request,
        json!({
            "schemaVersion": 1, "operation": request.method.as_str(), "state": "fresh",
            "refreshMode": "metadata", "generationId": status.generation_id,
            "repoRoot": root.to_string_lossy(), "storePath": db_path.to_string_lossy(),
            "sourceHash": status.source_hash, "complete": status.complete,
            "truncationReasons": status.truncation_reasons,
            "counts": {"nodes": status.nodes, "edges": status.edges, "files": status.files},
            "invalidatedPaths": [], "reusedFiles": status.files,
            "sourceObservation": status.source_observation,
        }),
    )
    .map(|response| with_unread_paths(request, response, &unread))
}

/// More unread entries than this are not named in a response; `scope.skipped.unreadable` counts all.
const MAX_UNREAD_PATHS: usize = 64;

/// Name the files and folders the discovery could not read, so the service has the watcher look at
/// them again. Left out where the response has no room for it: the refresh itself succeeded.
fn with_unread_paths(request: &BlueprintRequest, response: Value, unread: &[String]) -> Value {
    if unread.is_empty() || !response.is_object() {
        return response;
    }
    let mut named = response.clone();
    named["unreadPaths"] = json!(unread);
    let fits = crate::api::BlueprintResponse::success(
        request.request_id.clone(),
        request.generation.clone(),
        named.clone(),
    )
    .validate(crate::api::Bounds::default())
    .is_ok();
    if fits {
        named
    } else {
        response
    }
}

/// Changed paths and the post-change file set after HEAD moved, from Git alone (02.4). `None`
/// when the indexed revision is unknown or unchanged, or Git cannot answer completely; the caller
/// then runs full discovery. Unchanged files stay identity records; only the changed paths that
/// the walk would admit are read.
type HeadMoveDelta = (Vec<String>, Vec<graph::FileRecord>);

fn head_move_delta(
    root: &Path,
    stored: &StoredEnvelope,
    view: &RefreshView,
    context: &RequestContext,
) -> Result<Option<HeadMoveDelta>, BlueprintError> {
    let Some(observation) = stored.observation.as_ref() else {
        return Ok(None);
    };
    let indexed = observation
        .get("head")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let was_dirty = observation
        .get("dirty")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let Some(current) = crate::head_move::current_head(root) else {
        return Ok(None);
    };
    if indexed.is_empty() || indexed == current {
        return Ok(None);
    }
    let Some(changes) = crate::head_move::changed_paths_after_head_move(root, indexed, was_dirty)
    else {
        return Ok(None);
    };
    let stored_hashes = view.file_hashes()?;
    let known: HashSet<&str> = stored_hashes
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    let ignore = graph::RepoIgnore::for_root(root);
    let all = changes.all_paths();
    let mut files: Vec<graph::FileRecord> = stored_hashes
        .iter()
        .filter(|(path, _)| !all.contains(path))
        .map(|(path, hash)| identity_file_record(root, path, hash))
        .collect();
    for path in &changes.changed {
        context.check()?;
        if !known.contains(path.as_str()) && !ignore.admits_file(path) {
            continue;
        }
        if let Some(file) = stable_explicit_file(root, path)? {
            files.push(file);
        } else if read_denied(&root.join(path)) {
            // Full discovery keeps what is stored of it and reports it unread.
            return Ok(None);
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let changed = digest_delta(&stored_hashes, &files);
    Ok(Some((changed, files)))
}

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

/// Remove a staged-refresh label that no run is applying any more.
fn clear_staged_label(db_path: &Path) -> Result<(), BlueprintError> {
    let connection = open_store(db_path)?;
    crate::store_delta::clear_staged_refresh(&connection)
        .map_err(|error| store_error(StoreError::Sqlite(error)))
}

/// Remove a staged-refresh label left by a run that ended, holding the construction lease while it
/// does. A label under a live construction lease belongs to a build still applying it: the refresh
/// is refused with `blueprint_construction_in_progress` and the label kept.
fn clear_abandoned_staged_label(db_path: &Path) -> Result<(), BlueprintError> {
    let lease = db_path.with_file_name(CONSTRUCTION_LEASE_FILE);
    match rightkit_fs::Lease::try_acquire(&lease, &construction_lease_options()) {
        Ok(rightkit_fs::Acquire::Acquired(_held)) => clear_staged_label(db_path),
        Ok(rightkit_fs::Acquire::Held(holder))
            if holder.label == crate::graph_dir::PRUNE_LEASE_LABEL =>
        {
            clear_staged_label(db_path)
        }
        Ok(rightkit_fs::Acquire::Held(holder)) => Err(construction_in_progress(&holder)),
        Err(error) => Err(lease_failed(error)),
    }
}

/// Mark the generation complete in the transaction that publishes a batched build.
fn seal_build_complete(
    connection: &rightkit_db::rusqlite::Connection,
) -> Result<(), BlueprintError> {
    let sqlite = |error| store_error(StoreError::Sqlite(error));
    let mut manifest = crate::store_delta::read_manifest(connection)
        .map_err(sqlite)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_corrupt",
                "persisted generation manifest is missing",
            )
        })?;
    let object = manifest.as_object_mut().ok_or_else(|| {
        BlueprintError::new(
            "blueprint_store_corrupt",
            "persisted generation manifest is not an object",
        )
    })?;
    object.insert("complete".into(), json!(true));
    crate::store_delta::write_manifest(connection, &manifest).map_err(sqlite)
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

/// The bytes one partial refresh, and one refresh batch, may materialise: the smaller budget a
/// batched build sets on this thread, else the partial-refresh budget (lowered by
/// `REFRESH_BATCH_BYTES_ENV`).
fn refresh_budget_bytes() -> u64 {
    static OVERRIDE: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    BUILD_BATCH_IN_FORCE.with(Cell::get).unwrap_or_else(|| {
        let lowered = *OVERRIDE.get_or_init(|| {
            std::env::var(REFRESH_BATCH_BYTES_ENV)
                .ok()
                .and_then(|value| value.trim().parse::<u64>().ok())
        });
        lowered
            .map(|bytes| bytes.max(crate::memory::ESTIMATED_BYTES_PER_ROW * 2))
            .map_or(crate::memory::PARTIAL_REFRESH_BYTE_BUDGET, |bytes| {
                bytes.min(crate::memory::PARTIAL_REFRESH_BYTE_BUDGET)
            })
    })
}

/// Whether a partial refresh of `rows` rows fits the budget in force on this thread: the
/// partial-refresh budget, or the smaller one a batched build sets.
fn refresh_fits(rows: u64) -> bool {
    crate::memory::estimated_graph_bytes(rows) <= refresh_budget_bytes()
}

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

/// Apply a discovered delta that is too large for one partial refresh, over a graph too large for
/// a full build, as bounded batches of changed files. Each batch is a complete partial refresh
/// against the post-change file set (its own referrers and vanished-target reset), written into
/// one open transaction that later batches read through, so a batch sees the earlier ones and a
/// reader sees none of them: the whole delta publishes with one commit (02.3). Until then the
/// stored generation is untouched and its answers carry the `pending` label. A failure or deadline
/// rolls the whole delta back and the next refresh rediscovers it from the stored file hashes.
/// What the completed batches wrote is kept privately in `refresh-progress/` (see
/// `refresh_progress`), so the next attempt over the same generation applies that prefix again
/// instead of extracting it. The run holds the construction lease throughout and records one line
/// in `refresh-attempts.jsonl`. A batched first build keeps and resumes its progress the same way.
/// Deleted files go first so referrers of a deleted file are reset before later batches read them.
/// A batch whose own rows and referrers still exceed the budget fails with the typed error.
fn incremental_batches(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    files: Vec<graph::FileRecord>,
    changed: Vec<String>,
    repair: HashSet<String>,
) -> Result<Value, BlueprintError> {
    let attempt = crate::refresh_progress::Attempt::begin(root, request);
    let trace = ConstructionTrace::begin();
    let leased = match live_construction_holder(db_path) {
        // A build of this process that waits for the refresh guard this refresh holds cannot
        // finish while this one waits for its lease.
        Ok(Some(holder)) if holder.pid == std::process::id() => {
            Err(construction_in_progress(&holder))
        }
        Ok(_) => trace.hold_build_lease(root, request, context),
        Err(error) => Err(error),
    };
    let outcome = leased.and_then(|()| {
        run_batches(
            request,
            context,
            root,
            db_path,
            RefreshDelta {
                files,
                changed,
                repair,
            },
            RefreshRun {
                trace: &trace,
                attempt: &attempt,
            },
        )
    });
    attempt.finish(outcome)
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

fn run_batches(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    delta: RefreshDelta,
    run: RefreshRun<'_>,
) -> Result<Value, BlueprintError> {
    let RefreshDelta {
        files,
        changed,
        repair,
    } = delta;
    let batch_bytes = refresh_budget_bytes();
    run.attempt.reach("scan");
    let fingerprint = (
        crate::git_source_observation::git_source_observation(&root.to_string_lossy()),
        refresh_plan_digest(request, &files, &changed, &repair),
    );
    run.attempt.reach("plan");
    let after: HashSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
    // The change set arrives in no fixed order (the re-derived paths come from a hash set), and a
    // saved batch is only reusable when the next attempt cuts the same batches, so the order is
    // made a function of the paths alone. Deleted files stay first.
    let mut changed = changed;
    changed.sort_unstable();
    changed.dedup();
    changed.sort_by_key(|path| after.contains(path.as_str()));
    let mut batches: Vec<Vec<String>> = Vec::new();
    let mut batch_rows: Vec<u64> = Vec::new();
    {
        let view = RefreshView::open(db_path)?;
        let budget_rows = batch_bytes / crate::memory::ESTIMATED_BYTES_PER_ROW / 2;
        let mut current: Vec<String> = Vec::new();
        let mut rows = 0u64;
        for path in changed {
            context.check()?;
            let stored_rows = view.rows_for_path(&path)?;
            let cost = if stored_rows == 0 {
                NEW_FILE_ROW_ESTIMATE
            } else {
                stored_rows
            };
            if !current.is_empty() && rows.saturating_add(cost) > budget_rows {
                batches.push(std::mem::take(&mut current));
                batch_rows.push(rows);
                rows = 0;
            }
            rows = rows.saturating_add(cost);
            current.push(path);
        }
        if !current.is_empty() {
            batches.push(current);
            batch_rows.push(rows);
        }
    }
    let total = batches.len();
    let staged_paths: Vec<String> = batches.iter().flatten().cloned().collect();
    run.attempt.planned(total, staged_paths.len());
    if total == 0 {
        return Ok(Value::Null);
    }
    let log = PhaseLog::new(request);
    run.attempt.reach("stage");
    {
        let connection = open_store(db_path)?;
        crate::store_delta::write_staged_refresh(&connection, &staged_paths)
            .map_err(|error| store_error(StoreError::Sqlite(error)))?;
    }
    let published = stage_batches(
        request,
        context,
        root,
        db_path,
        StagePlan {
            files: &files,
            batches,
            batch_rows: &batch_rows,
            repair: &repair,
            log: &log,
            run: &run,
            fingerprint,
        },
    );
    let published = match published {
        Ok(done) => done,
        Err(error) => {
            // The stage rolled back; only its label is left.
            let _ = clear_staged_label(db_path);
            return Err(error);
        }
    };
    run.attempt.reach("repair");
    let mut response = finish_incremental(request, context, root, db_path, &log, published)?;
    if let Some(object) = response.as_object_mut() {
        object.insert("batches".into(), json!(total));
    }
    Ok(response)
}

/// Digest of what every batch of a refresh shares: this build and its extractors, the event, the
/// post-change file set by path (the resolvers ask which files exist), the hashes of the build
/// configuration files they read, the content hash of every file of the delta, and the repair set.
/// A batch's own files are also checked by hash on their own. The delta's hashes belong here
/// because a batch reads the current content of files outside it (framework intelligence reads
/// the other users of a shared domain from the post-change file set, including files of later
/// batches), so a saved batch is only valid while every file of the delta is as it was.
fn refresh_plan_digest(
    request: &BlueprintRequest,
    files: &[graph::FileRecord],
    changed: &[String],
    repair: &HashSet<String>,
) -> String {
    let mut digest = crate::refresh_progress::PlanDigest::new();
    digest.field(env!("CARGO_PKG_VERSION"));
    digest.field(graph::PROVIDER_VERSION);
    digest.field(&graph::GRAPH_SCHEMA_VERSION.to_string());
    digest.field(&format!("{:?}", parse_event_kind(request)));
    let delta: HashSet<&str> = changed.iter().map(String::as_str).collect();
    let mut inputs: Vec<(&str, &str)> = files
        .iter()
        .map(|file| {
            let hash = if crate::static_provider::is_build_config_file(&file.path)
                || delta.contains(file.path.as_str())
            {
                file.content_hash.as_str()
            } else {
                ""
            };
            (file.path.as_str(), hash)
        })
        .collect();
    inputs.sort_unstable();
    for (path, hash) in inputs {
        digest.field(path);
        digest.field(hash);
    }
    let mut repair: Vec<&str> = repair.iter().map(String::as_str).collect();
    repair.sort_unstable();
    digest.field("repair");
    for path in repair {
        digest.field(path);
    }
    digest.finish()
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

/// Open the refresh's saved progress for the generation this stage began from. Progress that does
/// not belong to it is deleted. A failure leaves the refresh to run without saved progress.
fn open_resume(
    root: &Path,
    stage: &Stage,
    attempt: &crate::refresh_progress::Attempt,
    fingerprint: RefreshFingerprint,
) -> Option<Resume> {
    let (observation, plan_digest) = fingerprint;
    let stored = match stage.view().envelope() {
        Ok(stored) => stored,
        Err(error) => {
            stderr_line!("blueprint refresh progress: base generation unreadable: {error}");
            return None;
        }
    };
    let (generation_id, sealed_at_unix_ms) = if is_build_seed(stored.observation.as_ref()) {
        (BATCHED_BUILD_SEED_DIGEST.to_owned(), None)
    } else {
        let sealed_at = stored
            .observation
            .as_ref()
            .and_then(|sealed| sealed.get("sealedAtUnixMs"))
            .and_then(Value::as_u64);
        (stored.generation_id, sealed_at)
    };
    let header = crate::refresh_progress::Header {
        format_version: crate::refresh_progress::FORMAT_VERSION,
        base_generation: crate::refresh_progress::BaseGeneration {
            generation_id,
            source_hash: stored.source_hash,
            sealed_at_unix_ms,
        },
        source_observation: observation.as_ref().map_or(Value::Null, |observed| {
            json!({"head": observed.head, "dirty": observed.dirty, "statusDigest": observed.status_digest})
        }),
        plan_digest,
    };
    match crate::refresh_progress::Progress::open(root, header) {
        Ok(progress) => {
            attempt.set_saved(progress.saved());
            Some(Resume {
                progress,
                observation,
            })
        }
        Err(message) => {
            stderr_line!("blueprint refresh progress: unavailable: {message}");
            None
        }
    }
}

/// Write a saved batch into the stage as the extraction would have, sealed with this request's
/// clock and observation. `false` when the saved record is unusable, before anything is written.
fn reuse_saved_batch(
    request: &BlueprintRequest,
    context: &RequestContext,
    stage: &Stage,
    resume: &mut Resume,
    record: crate::refresh_progress::BatchRecord,
) -> Result<bool, BlueprintError> {
    let index = record.index;
    let mut output = record.output;
    let aggregate = match output.source_aggregate.as_ref() {
        None => None,
        Some(value) => match value
            .get("aggregate")
            .and_then(Value::as_str)
            .and_then(|hash| crate::refresh_view::SourceAggregate::from_value(value, hash))
        {
            Some(aggregate) => Some(aggregate),
            None => {
                resume.progress.reject(index);
                return Ok(false);
            }
        },
    };
    let clock = request_source_clock(request);
    let observation = delta_source_observation(request, resume.observation.as_ref());
    for delta in &mut output.deltas {
        delta.source_clock = Some(clock);
        delta.source_observation = Some(observation.clone());
    }
    let options = ApplyOptions {
        cancellation: Some(context.cancellation.clone()),
        dependent_repairs: output.dependent_repairs,
        ..ApplyOptions::default()
    };
    delta_store::apply_file_deltas_on(&stage.conn, &output.deltas, &options)
        .map_err(|error| delta_error(context, error))?;
    if let (Some(aggregate), false) = (&aggregate, output.deltas.is_empty()) {
        crate::refresh_view::write_source_aggregate(&stage.conn, aggregate)?;
    }
    stage.deferred.set(stage.deferred.get() + output.deferred);
    stage.invalidated.borrow_mut().extend(output.invalidated);
    Ok(true)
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

fn stage_batches(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    plan: StagePlan<'_, '_, '_>,
) -> Result<Published, BlueprintError> {
    let StagePlan {
        files,
        batches,
        batch_rows,
        repair,
        log,
        run,
        fingerprint,
    } = plan;
    let total = batches.len();
    let stage = Stage::begin(db_path)?;
    let mut resume = open_resume(root, &stage, run.attempt, fingerprint);
    stage.capture.set(resume.is_some());
    let hashes: HashMap<&str, &str> = if resume.is_some() {
        files
            .iter()
            .map(|file| (file.path.as_str(), file.content_hash.as_str()))
            .collect()
    } else {
        HashMap::new()
    };
    let manifest_only = !repair.is_empty() && {
        let staged: Vec<&String> = batches.iter().flatten().collect();
        manifest_content_edit_only(&stage.view(), files, &staged, repair)
    };
    for (index, batch) in batches.into_iter().enumerate() {
        context.check()?;
        run.attempt.reach("batch");
        run.trace.heartbeat()?;
        let identity: Option<Vec<crate::refresh_progress::PathHash>> = resume.as_ref().map(|_| {
            batch
                .iter()
                .map(|path| crate::refresh_progress::PathHash {
                    path: path.clone(),
                    content_hash: hashes.get(path.as_str()).copied().unwrap_or("").to_owned(),
                })
                .collect()
        });
        let batch_files = batch.len();
        let mut reused = false;
        if let (Some(resume), Some(identity)) = (resume.as_mut(), identity.as_ref()) {
            if let Some(record) = resume.progress.load(index, identity) {
                reused = reuse_saved_batch(request, context, &stage, resume, record)?;
            }
        }
        if !reused {
            let view = stage.view();
            let stored = view.envelope()?;
            // Only the files the batch must derive again are applied; a cleared repair keeps the
            // rows it has. A batch left empty still counts, reports and publishes as planned.
            let paths: Vec<String> = batch
                .into_iter()
                .filter(|path| !(manifest_only && manifest_blind_repair(&view, root, path, repair)))
                .collect();
            if !paths.is_empty() {
                incremental_partial(
                    request,
                    context,
                    root,
                    db_path,
                    view,
                    stored,
                    Change::Discovered {
                        paths,
                        files: files.to_vec(),
                        repair: repair.clone(),
                    },
                    RefreshMode::Staged(&stage),
                )?;
            }
            if let (Some(resume), Some(identity), Some(output)) =
                (resume.as_mut(), identity, stage.captured.take())
            {
                if let Err(message) = resume.progress.save(index, identity, output) {
                    stderr_line!("blueprint refresh progress: batch {index} not saved: {message}");
                }
            }
        }
        run.attempt.batch_done(
            batch_files,
            batch_rows.get(index).copied().unwrap_or(0),
            reused,
        );
        if let Some(resume) = &resume {
            run.attempt.set_saved(resume.progress.saved());
        }
        log.mark(
            if reused { "batch_reused" } else { "batch" },
            (index + 1) as u64,
        );
    }
    context.check()?;
    run.attempt.reach("publish");
    stage.publish()?;
    run.attempt.mark_published();
    if resume.take().is_some() {
        match crate::refresh_progress::clear(root) {
            Ok(()) => run.attempt.set_saved(0),
            Err(message) => {
                stderr_line!("blueprint refresh progress: not deleted after publish: {message}")
            }
        }
    }
    log.mark("publish", total as u64);
    let invalidated = stage.invalidated.take();
    Ok(Published {
        deferred: stage.deferred.get(),
        reused: files.len().saturating_sub(invalidated.len()),
        invalidated,
    })
}

/// Whether the whole edit a staged refresh applies is the content of manifests it already holds,
/// and every other path it stages is a repair of a file present before and after: no file is
/// created, deleted or renamed, and no source or other configuration file changes.
fn manifest_content_edit_only(
    view: &RefreshView,
    files: &[graph::FileRecord],
    staged: &[&String],
    repair: &HashSet<String>,
) -> bool {
    let after: HashSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
    let mut edited = false;
    for path in staged {
        let held = after.contains(path.as_str()) && matches!(view.file_hash(path), Ok(Some(_)));
        let manifest = path.rsplit('/').next() == Some("Cargo.toml");
        if !held || !(repair.contains(*path) || manifest) {
            return false;
        }
        edited |= !repair.contains(*path);
    }
    edited
}

/// What a Rust file must spell before a manifest can change how it resolves: a `use`, `extern
/// crate` or `mod` item (`resolve_rust_all` reads `RustCrates` only for the first two), a `crate`
/// path, an `include` of another file, or a mention of Cargo. Matched on the raw bytes, so a
/// comment or a longer word counts too: the check errs toward deriving again.
const MANIFEST_NEEDLES: [&[u8]; 7] = [
    b"use", b"extern", b"mod", b"crate", b"include", b"Cargo", b"CARGO",
];

/// Whether `path`, a forced repair of a refresh whose edit is manifest content only (see
/// `manifest_content_edit_only`), derives the rows it already has. It must be a Rust file whose
/// stored hash and surface hash exist and whose bytes, read now, hash to the stored hash and hold
/// no `MANIFEST_NEEDLES`. Then no manifest content reaches it: its imports are never resolved
/// through `RustCrates`, and the file-input and framework providers read only its own text and
/// which paths exist, which this edit leaves as they were. A file that cannot be read in full,
/// holds a NUL, or is in doubt in any way is derived again.
fn manifest_blind_repair(
    view: &RefreshView,
    root: &Path,
    path: &str,
    repair: &HashSet<String>,
) -> bool {
    if !repair.contains(path)
        || !path.ends_with(".rs")
        || crate::static_provider::is_build_config_file(path)
        || !matches!(view.surface_hash(path), Ok(Some(_)))
    {
        return false;
    }
    let Ok(Some(stored)) = view.file_hash(path) else {
        return false;
    };
    let Ok(Some(file)) = stable_explicit_file(root, path) else {
        return false;
    };
    normalize_digest(&stored) == normalize_digest(&file.content_hash)
        && !file.bytes.contains(&0)
        && !MANIFEST_NEEDLES.iter().any(|needle| {
            file.bytes
                .windows(needle.len())
                .any(|window| window == *needle)
        })
}

/// The answer to a partial refresh whose deltas are committed: repair the dependents it deferred
/// (a deadline or cancel leaves the rest recorded for the next refresh, so it is reported, not
/// returned as a failure of the committed delta) and describe the store.
fn finish_incremental(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    log: &PhaseLog<'_>,
    published: Published,
) -> Result<Value, BlueprintError> {
    let mut skipped_dependent_repairs = 0u64;
    let pending_dependent_repairs = if published.deferred == 0 {
        0
    } else {
        // The delta is committed. A deadline or cancel during the repairs leaves the rest
        // recorded for the next refresh, so it is reported, not returned as a failure of the
        // committed delta. Any other error is returned.
        match repair_pending_dependents(
            request,
            context,
            root,
            db_path,
            RepairStamp::Request,
            &mut skipped_dependent_repairs,
        ) {
            Ok(()) => 0,
            Err(error)
                if error.code == BlueprintError::deadline().code
                    || error.code == BlueprintError::cancelled().code =>
            {
                RefreshView::open(db_path)?.dependent_repairs()?.paths.len() as u64
            }
            Err(error) => return Err(error),
        }
    };
    log.mark("dependent_repairs", published.deferred as u64);
    // A dropped dependent is never repaired, so the graph is not complete until a refresh says so.
    let state = if pending_dependent_repairs == 0 && skipped_dependent_repairs == 0 {
        "fresh"
    } else {
        "stale"
    };
    let status = post_apply_status(db_path)?;
    log.mark("status", 0);
    let mut response = bounded_generation_response(
        request,
        json!({
            "schemaVersion": 1, "operation": request.method.as_str(), "state": state,
            "refreshMode": "incremental",
            "deferredDependents": published.deferred, "pendingDependentRepairs": pending_dependent_repairs,
            "generationId": status.generation_id, "repoRoot": root.to_string_lossy(), "storePath": db_path.to_string_lossy(),
            "sourceHash": status.source_hash, "complete": status.complete, "truncationReasons": status.truncation_reasons,
            "counts": {"nodes": status.nodes, "edges": status.edges, "files": status.files},
            "sourceClock": request.input.get("sourceClock").cloned().unwrap_or(Value::Null), "eventKind": request.input.get("eventKind").cloned().unwrap_or(Value::Null),
            "invalidatedPaths": published.invalidated, "reusedFiles": published.reused, "sourceObservation": status.source_observation
        }),
    )?;
    if skipped_dependent_repairs > 0 {
        if let Some(object) = response.as_object_mut() {
            object.insert(
                "skippedDependentRepairs".into(),
                json!(skipped_dependent_repairs),
            );
        }
    }
    Ok(response)
}

/// Largest number of dependents one repair batch rewrites (bogusyogi/rightkit#2014).
const DEPENDENT_REPAIR_BATCH_MAX_FILES: usize = 256;

/// Whose source clock and observation a repair batch writes; see `repair_pending_dependents`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepairStamp {
    Request,
    Stored,
}

/// Repair the dependents a refresh recorded as pending, in bounded batches (bogusyogi/rightkit#2014).
///
/// A refresh whose late dependents exceed `PARTIAL_REFRESH_BYTE_BUDGET`, over a graph too large
/// for a full build, commits the changed files and their referrers and records the dependents
/// with the node ids that delta removed. Each batch here re-reads its dependents' stored facts,
/// resets non-call edges to those removed ids (as the one-transaction path does), re-resolves
/// calls against the committed post-change symbols, and in one transaction writes the repair
/// deltas and removes the batch from the pending set. Progress persists batch by batch, so a
/// deadline or cancel leaves the rest recorded and the next refresh resumes here.
/// A dependent whose stored facts are missing leaves the pending set and is counted in `skipped`.
///
/// `stamp` says whose source clock and observation the repair deltas carry. Right after the
/// triggering delta it is the request's (`RepairStamp::Request`). A resume before a new request's
/// changes are applied keeps the store's own (`RepairStamp::Stored`), so a store whose repairs
/// finish but whose new changes then fail never reads as caught up to that request.
fn repair_pending_dependents(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    stamp: RepairStamp,
    skipped: &mut u64,
) -> Result<(), BlueprintError> {
    // Smaller than a partial refresh's batches: a repair batch is one transaction, and one that
    // cannot finish inside a request deadline would roll back on every attempt. Unmeasured.
    let budget_rows =
        crate::memory::PARTIAL_REFRESH_BYTE_BUDGET / crate::memory::ESTIMATED_BYTES_PER_ROW / 8;
    let log = PhaseLog::new(request);
    // Repair passes never add or remove files, so the file set and the observation are read once.
    let mut snapshot: Option<(
        HashSet<String>,
        Option<crate::git_source_observation::GitSourceObservation>,
    )> = None;
    loop {
        context.check()?;
        let view = RefreshView::open(db_path)?;
        let pending = view.dependent_repairs()?;
        if pending.is_empty() {
            return Ok(());
        }
        let (after_paths, observation) = match snapshot.take() {
            Some(cached) => cached,
            None => (
                view.file_paths()?.into_iter().collect::<HashSet<String>>(),
                crate::git_source_observation::git_source_observation(&root.to_string_lossy()),
            ),
        };
        let mut batch: Vec<String> = Vec::new();
        let mut done: Vec<String> = Vec::new();
        let mut rows = 0u64;
        for path in &pending.paths {
            if !after_paths.contains(path) {
                // Deleted since it was recorded: nothing is left to repair.
                done.push(path.clone());
                continue;
            }
            let cost = view.rows_for_path(path)?.max(1);
            if !batch.is_empty()
                && (rows.saturating_add(cost) > budget_rows
                    || batch.len() >= DEPENDENT_REPAIR_BATCH_MAX_FILES)
            {
                break;
            }
            rows = rows.saturating_add(cost);
            batch.push(path.clone());
        }
        let stored_clock = view.applied_clock()?;
        let vanished: HashSet<&str> = pending.vanished.iter().map(String::as_str).collect();
        let mut facts_by_path: HashMap<String, graph::FileFacts> = HashMap::new();
        for path in &batch {
            context.check()?;
            if let Some(mut facts) = view.facts(path)? {
                facts.edges.retain(|edge| {
                    !(crate::framework_refresh::is_framework_edge(edge)
                        && edge
                            .target
                            .as_deref()
                            .is_some_and(|target| vanished.contains(target)))
                });
                for edge in facts.edges.iter_mut() {
                    if edge.kind != "CALLS"
                        && edge
                            .target
                            .as_deref()
                            .is_some_and(|target| vanished.contains(target))
                    {
                        graph::unresolve_edge(edge);
                    }
                }
                facts_by_path.insert(path.clone(), facts);
            } else {
                // The one-transaction path refuses here; a pending repair that refused would block
                // every later refresh, so it is dropped and counted, and the refresh reads stale.
                *skipped += 1;
                stderr_line!(
                    "{}",
                    json!({"event":"blueprint_dependent_repair_skipped","path":path,"reason":"stored source facts unavailable"})
                );
            }
            done.push(path.clone());
        }
        let mut call_names = HashSet::new();
        for facts in facts_by_path.values() {
            for edge in &facts.edges {
                if edge.kind != "CALLS" {
                    continue;
                }
                if let Some(name) = edge
                    .evidence
                    .first()
                    .and_then(|evidence| evidence.get("callName"))
                    .and_then(Value::as_str)
                {
                    call_names.insert(name.to_owned());
                }
            }
        }
        // Every stored symbol is post-change: the triggering delta is committed and a dependent's
        // own symbols did not change, so the stored rows are the resolution set.
        let mut stand_ins: Vec<crate::model::GraphNode> = Vec::new();
        for (name, entries) in view.symbols_named(&call_names)? {
            for (id, path, labels) in entries {
                stand_ins.push(identity_symbol_stub(id, name.clone(), path, labels));
            }
        }
        for path in &after_paths {
            stand_ins.push(identity_file_stub(path));
        }
        let resolution_index = graph::symbol_index(stand_ins.iter());
        let module_index = crate::module_resolution::JsPathIndex::new(root, &after_paths);
        for facts in facts_by_path.values_mut() {
            graph::resolve_file_facts_edges_with_modules(
                facts,
                &resolution_index,
                Some(&module_index),
            );
        }
        // A repair rewrites derived rows of files whose content did not change, so the sealed
        // identity stays as stored; only the repaired files need their hash, for their deltas.
        let source_hash = view.envelope()?.source_hash;
        let config_files = view.config_files()?;
        let mut source_files: Vec<graph::FileRecord> = Vec::with_capacity(facts_by_path.len());
        for path in facts_by_path.keys() {
            if let Some(hash) = view.file_hash(path)? {
                source_files.push(identity_file_record(root, path, &hash));
            }
        }
        drop(view);
        let config_digest = crate::static_provider::build_config_digest(
            &config_files
                .iter()
                .map(|(path, hash)| crate::static_provider::ConfigDigestInput {
                    path,
                    content_hash: Some(hash),
                })
                .collect::<Vec<_>>(),
        );
        let source_clock = match stamp {
            RepairStamp::Request => request_source_clock(request),
            RepairStamp::Stored => stored_clock,
        };
        let source_files_by_path: HashMap<&str, &graph::FileRecord> = source_files
            .iter()
            .map(|file| (file.path.as_str(), file))
            .collect();
        let mut repaired = facts_by_path.keys().cloned().collect::<Vec<_>>();
        repaired.sort();
        let mut deltas = Vec::with_capacity(repaired.len());
        for path in &repaired {
            context.check()?;
            let mut delta = file_delta_from_graph(
                path,
                EventKind::Repair,
                facts_by_path.remove(path),
                source_files_by_path.get(path.as_str()).copied(),
                Vec::new(),
                source_clock,
                &source_hash,
                config_digest.clone(),
                observation.clone(),
                request,
            )?;
            if stamp == RepairStamp::Stored {
                // Keep the stored observation: the apply falls back to it when a delta carries none.
                delta.source_observation = None;
            }
            deltas.push(delta);
        }
        let mut connection = open_store(db_path)?;
        delta_store::apply_file_deltas(
            &mut connection,
            &deltas,
            ApplyOptions {
                cancellation: Some(context.cancellation.clone()),
                dependent_repairs: Some(crate::store_delta::DependentRepairsUpdate {
                    add: crate::store_delta::DependentRepairs::default(),
                    done,
                }),
                ..ApplyOptions::default()
            },
        )
        .map_err(|error| delta_error(context, error))?;
        log.mark("dependent_repair_batch", repaired.len() as u64);
        crate::memory::release_unused_memory();
        snapshot = Some((after_paths, observation));
    }
}

/// The unchanged files a change set makes derive again: those whose Rust edges follow a changed
/// `Cargo.toml`, crate root or file set, and those whose file-input edges follow which named files
/// exist. `changed` holds the event's paths whose content differs from the stored; a path saved
/// with the same content moves no edge and widens nothing. The answer holds only files present
/// before and after that the event does not change itself.
fn rederive_scope_for(
    view: &RefreshView,
    root: &Path,
    files: &dyn graph::FileLookup,
    rust_crates: &std::sync::OnceLock<std::sync::Arc<graph::rust_crates::RustCrates>>,
    changed: &[String],
    before_paths: &dyn graph::FileLookup,
    after_paths: &dyn graph::FileLookup,
) -> Result<HashSet<String>, BlueprintError> {
    let structural: std::collections::BTreeSet<String> = changed
        .iter()
        .filter(|path| before_paths.contains(path) != after_paths.contains(path))
        .cloned()
        .collect();
    let mut wanted = graph::rust_crates::RustCrates::rederive_scope(
        files,
        rust_crates,
        changed,
        &structural,
        &|paths| view.referencing_paths(paths).ok(),
    );
    if !structural.is_empty() {
        wanted.extend(crate::providers::file_inputs::readers_of(
            root,
            files,
            &structural,
        ));
        let deleted: Vec<String> = structural
            .iter()
            .filter(|path| !after_paths.contains(path))
            .cloned()
            .collect();
        wanted.extend(view.input_readers(&deleted)?);
    }
    Ok(wanted
        .into_iter()
        .filter(|path| {
            before_paths.contains(path)
                && after_paths.contains(path)
                && !changed.contains(path)
                // One kept without being read has nothing to derive from; refusing would block it all.
                && !read_denied(&root.join(path))
        })
        .collect())
}

/// Gives the identity records of `paths` that carry no hash the stored one, for a refresh that
/// hands its whole file list to the batches. Only the named paths read a stored hash.
fn hydrate_paths(
    view: &RefreshView,
    files: &mut [graph::FileRecord],
    paths: &[String],
) -> Result<(), BlueprintError> {
    let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
    for file in files
        .iter_mut()
        .filter(|file| file.content_hash.is_empty() && wanted.contains(file.path.as_str()))
    {
        if let Some(hash) = view.file_hash(&file.path)? {
            file.content_hash = hash.clone();
            file.semantic_content_hash = hash;
        }
    }
    Ok(())
}

/// The paths an explicit event creates and the paths it removes from the stored file set.
fn event_file_changes(
    event_kind: EventKind,
    paths: &[String],
    rename_to: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    match event_kind {
        EventKind::Delete => (Vec::new(), paths.to_vec()),
        EventKind::Rename => (
            rename_to.map(str::to_owned).into_iter().collect(),
            paths.first().cloned().into_iter().collect(),
        ),
        _ => (paths.to_vec(), Vec::new()),
    }
}

/// The stored and post-event path sets of an explicit event and the identity records of the
/// post-event files: observed records for the event's paths, path-only records for the rest (a
/// build-config file also carries its hash, which the config digest reads). A record with no hash
/// gets its stored one when a batch rewrites its file. Built only where an event is handed to
/// the batches whole (a rename that cannot be one delta, a delta too large for one refresh); a
/// refresh that applies one delta asks the stored file set through `StoredFiles` instead.
type ExplicitIdentityDelta = (HashSet<String>, HashSet<String>, Vec<graph::FileRecord>);

fn explicit_identity(
    view: &RefreshView,
    root: &Path,
    event_kind: EventKind,
    paths: &[String],
    rename_to: Option<&str>,
    observed: &HashMap<String, graph::FileRecord>,
) -> Result<ExplicitIdentityDelta, BlueprintError> {
    let before_paths: HashSet<String> = view.file_paths()?.into_iter().collect();
    let mut after_paths = before_paths.clone();
    match event_kind {
        EventKind::Delete => {
            for path in paths {
                after_paths.remove(path);
            }
        }
        EventKind::Rename => {
            after_paths.remove(&paths[0]);
            if let Some(destination) = rename_to {
                after_paths.insert(destination.to_owned());
            }
        }
        _ => {
            for path in paths {
                after_paths.insert(path.clone());
            }
        }
    }
    let event_paths: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let config_hashes: HashMap<String, String> = view.config_files()?.into_iter().collect();
    let mut files: Vec<graph::FileRecord> = before_paths
        .iter()
        .filter(|path| !event_paths.contains(path.as_str()))
        .map(|path| {
            identity_file_record(
                root,
                path,
                config_hashes.get(path).map_or("", String::as_str),
            )
        })
        .collect();
    files.extend(observed.values().cloned());
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((before_paths, after_paths, files))
}

/// The source aggregate of the stored files with the event's `paths` replaced by their `current`
/// records: the base a refresh seals when the store carries no aggregate that matches its
/// manifest (a store sealed before aggregates). It is built from the stored rows, never the disk,
/// so a file changed on disk whose event is not applied yet keeps its stored hash in it and its
/// own later delta replaces the entry it really holds.
fn stored_source_aggregate(
    view: &RefreshView,
    root: &Path,
    paths: &[String],
    current: &[Option<&graph::FileRecord>],
) -> Result<crate::refresh_view::SourceAggregate, BlueprintError> {
    let event: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let mut files: Vec<graph::FileRecord> = view
        .file_hashes()?
        .into_iter()
        .filter(|(path, _)| !event.contains(path.as_str()))
        .map(|(path, hash)| identity_file_record(root, &path, &hash))
        .collect();
    files.extend(current.iter().flatten().map(|file| (*file).clone()));
    Ok(crate::refresh_view::SourceAggregate::from_files(&files))
}

#[allow(clippy::too_many_arguments)] // the refresh request context, passed through as the caller holds it
fn incremental_partial(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    view: RefreshView,
    stored: StoredEnvelope,
    change: Change,
    mode: RefreshMode<'_>,
) -> Result<Value, BlueprintError> {
    let batched = matches!(mode, RefreshMode::Staged(_));
    let pending_report: Vec<Value> = match &change {
        Change::Explicit(pending) => pending.clone(),
        Change::Discovered { paths, .. } => paths.iter().cloned().map(Value::String).collect(),
    };
    let unsupported = |reason: &str| {
        let mut error = BlueprintError::new("blueprint_incremental_unsupported", reason);
        error.details =
            Some(json!({"preservedGeneration": true, "pendingChanges": pending_report.clone()}));
        error
    };
    let log = PhaseLog::new(request);
    let Some(requested_kind) = parse_event_kind(request) else {
        return Err(unsupported("event kind lacks incremental implementation"));
    };
    // A discovered change set is a difference against the stored hashes, whatever event named the
    // refresh: a rename sent to batches arrives as its two ends, applied as ordinary changes.
    let event_kind =
        if requested_kind == EventKind::Rename && matches!(change, Change::Discovered { .. }) {
            EventKind::Modify
        } else {
            requested_kind
        };
    let forced_repair: HashSet<String> = match &change {
        Change::Discovered { repair, .. } => repair.clone(),
        Change::Explicit(_) => HashSet::new(),
    };
    let (mut paths, discovered_files) = match change {
        Change::Explicit(pending) => (
            pending
                .iter()
                .filter_map(Value::as_str)
                .map(graph::normalize_path)
                .collect::<Vec<_>>(),
            None,
        ),
        Change::Discovered { paths, files, .. } => (paths, Some(files)),
    };
    if paths.iter().any(|path| {
        path.is_empty()
            || path.starts_with('/')
            || path.split('/').any(|part| part == "..")
            || path.starts_with(".agent/")
    }) {
        return Err(unsupported("pending path is outside incremental scope"));
    }
    paths.dedup();
    let discovered = discovered_files.is_some();
    let rename_to = if event_kind == EventKind::Rename {
        if discovered {
            return Err(unsupported("rename requires old & new paths"));
        }
        let destination = request
            .input
            .get("renameTo")
            .and_then(Value::as_str)
            .map(graph::normalize_path);
        match (paths.len(), destination) {
            (1, Some(destination)) if !destination.is_empty() => {
                paths.push(destination);
                Some(paths[1].clone())
            }
            (2, None) => Some(paths[1].clone()),
            (2, Some(destination)) if destination == paths[1] => Some(destination),
            _ => return Err(unsupported("rename requires old & new paths")),
        }
    } else {
        paths.sort();
        None
    };
    if paths.is_empty() {
        return Err(unsupported("explicit event set is empty"));
    }
    context.check()?;

    // Paths only: no stored hash or evidence is read for a file the event does not name.
    let mut observed = HashMap::<String, graph::FileRecord>::new();
    let mut changed_paths = Vec::new();
    let mut noop_paths = Vec::new();
    let mut discovered_identity: Option<(HashSet<String>, Vec<graph::FileRecord>)> = None;
    if let Some(files) = discovered_files {
        // A discovered change set is already a difference against the stored hashes, and the
        // digest-only scan is the post-change identity of every file.
        let after: HashSet<String> = files.iter().map(|file| file.path.clone()).collect();
        let mut files = files;
        // The batch's own paths are sealed against their stored hashes, so they carry them.
        hydrate_paths(&view, &mut files, &paths)?;
        discovered_identity = Some((after, files));
        changed_paths = paths.clone();
    } else {
        // A path the stored graph never held and the disk no longer has is an editor or atomic-save
        // temp file that came and went: nothing to apply, so it is dropped from the event rather
        // than failing the refresh (chokidar folds such unlink+add pairs; Watchman settles them).
        let mut vanished = HashSet::<String>::new();
        if event_kind == EventKind::Delete {
            // A delete of a folder (a move to the Recycle Bin or out of the repository arrives as
            // one event for the folder) is a delete of every stored file beneath it; a delete of a
            // path with no stored file and no stored child never held anything.
            let mut expanded = Vec::with_capacity(paths.len());
            for path in &paths {
                if view.file_hash(path)?.is_some() {
                    expanded.push(path.clone());
                    continue;
                }
                let children = view.paths_under(path)?;
                if children.is_empty() {
                    vanished.insert(path.clone());
                } else {
                    expanded.extend(children);
                }
            }
            expanded.sort();
            expanded.dedup();
            paths = expanded;
            paths.extend(vanished.iter().cloned());
        }
        for path in &paths {
            if vanished.contains(path) {
                continue;
            }
            let is_deleted = event_kind == EventKind::Delete
                || (event_kind == EventKind::Rename && Some(path.as_str()) != rename_to.as_deref());
            if is_deleted {
                continue;
            }
            context.check()?;
            let was_stored = view.file_hash(path)?.is_some();
            match stable_explicit_file(root, path) {
                Ok(Some(file)) => {
                    observed.insert(path.clone(), file);
                }
                Ok(None) if event_kind != EventKind::Rename && !was_stored => {
                    vanished.insert(path.clone());
                }
                Ok(None) => return Err(unsupported(&format!("source path is absent: {path}"))),
                Err(error) => return Err(error),
            }
        }
        if !vanished.is_empty() {
            paths.retain(|path| !vanished.contains(path));
        }
        for path in &paths {
            let previous = view.file_hash(path)?;
            let current_digest = observed.get(path).map(|file| file.content_hash.as_str());
            let same_digest = previous
                .as_deref()
                .zip(current_digest)
                .is_some_and(|(before, after)| normalize_digest(before) == normalize_digest(after));
            if event_kind != EventKind::Repair
                && event_kind != EventKind::Rename
                && same_digest
                && !forced_repair.contains(path)
            {
                noop_paths.push(path.clone());
            } else {
                changed_paths.push(path.clone());
            }
        }
        if event_kind == EventKind::Modify && paths.iter().any(|path| !observed.contains_key(path))
        {
            return Err(unsupported("modify path is absent from repository"));
        }
    }
    log.mark("observe", observed.len() as u64);

    // A rename whose source is unknown to the stored graph (for example an atomic save that
    // renames an untracked temp file over a source path), or whose source survives the event,
    // cannot be applied as one path-scoped delta. Decide that before anything is written and
    // rebuild the root, rather than applying part of it and failing as unsupported.
    if event_kind == EventKind::Rename {
        let old = &paths[0];
        let old_survives = rename_to.as_deref() == Some(old.as_str());
        if old_survives || view.file_hash(old)?.is_none() {
            let (before_paths, after_paths, source_files) = explicit_identity(
                &view,
                root,
                event_kind,
                &paths,
                rename_to.as_deref(),
                &observed,
            )?;
            // No full-build fallback for a valid graph (02.3): both ends of the rename are
            // applied as ordinary discovered changes against the post-change file set.
            let mut rename_ends = vec![old.clone()];
            rename_ends.extend(rename_to.clone());
            // The re-derive scope of both ends is computed here, once; the batches carry it.
            let mut repair: HashSet<String> = {
                let file_map: std::collections::BTreeMap<String, &graph::FileRecord> = source_files
                    .iter()
                    .map(|file| (file.path.clone(), file))
                    .collect();
                let crates = std::sync::OnceLock::new();
                rederive_scope_for(
                    &view,
                    root,
                    &file_map,
                    &crates,
                    &rename_ends,
                    &before_paths,
                    &after_paths,
                )?
            };
            repair.extend(
                rename_ends
                    .iter()
                    .filter(|path| before_paths.contains(*path) && after_paths.contains(*path))
                    .cloned(),
            );
            let ends: HashSet<String> = rename_ends.iter().cloned().collect();
            rename_ends.extend(repair.iter().filter(|path| !ends.contains(*path)).cloned());
            drop(view);
            return incremental_batches(
                request,
                context,
                root,
                db_path,
                source_files,
                rename_ends,
                repair,
            );
        }
    }

    // The sealed identity is the stored aggregate with the event's files replaced: only the
    // event's paths are read, so the cost follows the change and not the repository.
    let (sealed, stored_base) = {
        let event_set: HashSet<&str> = paths.iter().map(String::as_str).collect();
        let discovered_index: HashMap<&str, &graph::FileRecord> = match &discovered_identity {
            Some((_, files)) => files
                .iter()
                .filter(|file| event_set.contains(file.path.as_str()))
                .map(|file| (file.path.as_str(), file))
                .collect(),
            None => HashMap::new(),
        };
        let current: Vec<Option<&graph::FileRecord>> = paths
            .iter()
            .map(|path| {
                if discovered {
                    discovered_index.get(path.as_str()).copied()
                } else {
                    observed.get(path)
                }
            })
            .collect();
        let sealed = view.sealed_identity(&stored.source_hash, &paths, &current)?;
        let stored_base = if sealed.aggregate.is_none() && !changed_paths.is_empty() {
            Some(stored_source_aggregate(&view, root, &paths, &current)?)
        } else {
            None
        };
        (sealed, stored_base)
    };
    let config_digest = sealed.config_digest;
    let (source_hash, source_aggregate) = match sealed.aggregate.or(stored_base) {
        Some(aggregate) => (aggregate.hash(), Some(aggregate)),
        None => (stored.source_hash.clone(), None),
    };
    // An explicit event whose every path vanished changes and persists nothing, so its live Git
    // observation is only reported: the caller reads it after releasing the refresh guard.
    let defer_observation = !discovered
        && changed_paths.is_empty()
        && noop_paths.is_empty()
        && matches!(mode, RefreshMode::Whole);
    let observation = if defer_observation {
        None
    } else {
        crate::git_source_observation::git_source_observation(&root.to_string_lossy())
    };
    let source_clock = request_source_clock(request);
    if changed_paths.is_empty() {
        let (stored_nodes, stored_edges, stored_files) = view.counts()?;
        drop(view);
        let mut deltas = Vec::new();
        for path in &noop_paths {
            deltas.push(file_delta_from_graph(
                path,
                event_kind,
                None,
                observed.get(path),
                Vec::new(),
                source_clock,
                &source_hash,
                config_digest.clone(),
                observation.clone(),
                request,
            )?);
        }
        if !deltas.is_empty() {
            let mut connection = open_store(db_path)?;
            delta_store::apply_file_deltas(
                &mut connection,
                &deltas,
                ApplyOptions {
                    cancellation: Some(context.cancellation.clone()),
                    ..ApplyOptions::default()
                },
            )
            .map_err(|error| delta_error(context, error))?;
        }
        let mut response = json!({
            "schemaVersion": 1, "operation": request.method.as_str(), "state": "fresh", "refreshMode": "incremental_noop",
            "generationId": stored.generation_id, "repoRoot": root.to_string_lossy(), "storePath": db_path.to_string_lossy(),
            "sourceHash": stored.source_hash, "complete": stored.complete, "truncationReasons": stored.truncation_reasons,
            "counts": {"nodes": stored_nodes, "edges": stored_edges, "files": stored_files},
            "invalidatedPaths": [], "reusedFiles": stored_files,
            "sourceObservation": {"sourceClock": request.input.get("sourceClock"), "eventKind": request.input.get("eventKind"),
                "paths": request.input.get("paths"), "head": observation.as_ref().map(|value| value.head.clone()),
                "dirty": observation.as_ref().map(|value| value.dirty), "statusDigest": observation.as_ref().map(|value| value.status_digest.clone()),
                "sealedAtUnixMs": now_unix_ms()}
        });
        if defer_observation {
            // The caller reads the Git fields once it has released the refresh guard.
            response[DEFERRED_OBSERVATION] = json!(true);
            return Ok(response);
        }
        return bounded_generation_response(request, response);
    }

    log.mark("detect", changed_paths.len() as u64);
    // A rewrite needs the path set the resolvers read; it is built here, from the path column
    // alone, and never for an event that changes nothing.
    let discovered_files: Vec<graph::FileRecord> = discovered_identity
        .map(|(_, files)| files)
        .unwrap_or_default();
    let provider_file_map: std::collections::BTreeMap<String, &graph::FileRecord> =
        discovered_files
            .iter()
            .map(|file| (file.path.clone(), file))
            .collect();
    let (event_added, event_removed) = event_file_changes(event_kind, &paths, rename_to.as_deref());
    let before_files = crate::refresh_view::StoredFiles::new(&view, root, Vec::new(), Vec::new());
    let after_files = crate::refresh_view::StoredFiles::new(
        &view,
        root,
        event_added.clone(),
        event_removed.clone(),
    );
    let before_paths: &dyn graph::FileLookup = &before_files;
    let after_paths: &dyn graph::FileLookup = if discovered {
        &provider_file_map
    } else {
        &after_files
    };
    // Rebuild set: the changed files plus the files whose edges point at their nodes. A caller
    // whose edge targets a symbol that moved or vanished is the only file a change can leave
    // inconsistent; files that merely sit near it in the graph are untouched.
    let (stored_nodes, stored_edges, stored_files) = view.counts()?;
    let stored_rows = stored_nodes.saturating_add(stored_edges);
    let after_total: u64 = if discovered {
        provider_file_map.len() as u64
    } else {
        let created = event_added
            .iter()
            .filter(|path| !before_paths.contains(path))
            .count() as u64;
        let deleted = event_removed
            .iter()
            .filter(|path| before_paths.contains(path) && !event_added.contains(path))
            .count() as u64;
        stored_files.saturating_add(created).saturating_sub(deleted)
    };
    let mut ordered = changed_paths
        .iter()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    // Kept per changed path, so a changed file whose surface turns out unchanged (02.1) can drop
    // the referrers only it brought in.
    let mut referrers_of: HashMap<String, std::collections::BTreeSet<String>> = HashMap::new();
    for path in &changed_paths {
        let referrers = view.referencing_paths(std::slice::from_ref(path))?;
        for referrer in &referrers {
            if before_paths.contains(referrer) && after_paths.contains(referrer) {
                ordered.insert(referrer.clone());
            }
        }
        referrers_of.insert(path.clone(), referrers);
    }
    // Rust edges follow `Cargo.toml`, crate roots and which files exist, and file-input edges
    // follow which named files exist: a refresh derives again every unchanged file such a change
    // can re-resolve, so its graph equals a full build's. They are rebuilt as repairs, not as the
    // event kind.
    let rust_crates: std::sync::OnceLock<std::sync::Arc<graph::rust_crates::RustCrates>> =
        std::sync::OnceLock::new();
    // The scope is computed once, over the whole change set, by the call that starts a refresh. A
    // batch of a staged refresh never computes it again: its members are the paths it was given,
    // and the ones the scope chose arrive in `forced_repair`.
    let rederived: HashSet<String> = if batched {
        HashSet::new()
    } else {
        rederive_scope_for(
            &view,
            root,
            after_paths,
            &rust_crates,
            &changed_paths,
            before_paths,
            after_paths,
        )?
    };
    // An unchanged path of the event that the scope re-derives is derived again, not skipped.
    noop_paths.retain(|path| !rederived.contains(path));
    for path in &rederived {
        ordered.insert(path.clone());
    }
    changed_paths.extend(rederived.iter().cloned());
    // The set every refresh path carries on to the store as repairs: this event's re-derive set
    // and what an earlier call of a batched refresh was already told to re-derive.
    let repair_set: HashSet<String> = rederived.union(&forced_repair).cloned().collect();
    let mut ordered = ordered.into_iter().collect::<Vec<_>>();
    let mut affected_rows = 0u64;
    for path in &ordered {
        affected_rows = affected_rows.saturating_add(view.rows_for_path(path)?);
    }
    log.mark("closure", ordered.len() as u64);
    context.check()?;
    // The percentage rule only matters for repositories large enough that a partial rewrite of a
    // quarter of the files costs more than one build.
    let share_exceeded = ordered.len() >= crate::memory::PARTIAL_REFRESH_PERCENT_MIN_FILES
        && (ordered.len() as u64).saturating_mul(100)
            > after_total.saturating_mul(crate::memory::PARTIAL_REFRESH_MAX_FILE_PERCENT);
    let mut over_budget = if batched {
        // A batch has no share rule; only its own row budget bounds it.
        !refresh_fits(affected_rows)
    } else {
        share_exceeded || !refresh_fits(affected_rows)
    };
    // Dependents left for the durable repair batches (#2014): referrers here, late dependents below.
    let mut deferred_dependents: Vec<String> = Vec::new();
    if over_budget {
        // A referrer is a repair, not a rebuild. Over a graph too large for a full build, rebuild
        // the changed files alone when they fit and send their referrers to the pending set,
        // rather than deferring the whole refresh forever (#2014).
        let changed_only: HashSet<&str> = changed_paths.iter().map(String::as_str).collect();
        let mut changed_rows = 0u64;
        for path in &changed_paths {
            changed_rows = changed_rows.saturating_add(view.rows_for_path(path)?);
        }
        if refresh_fits(changed_rows) {
            deferred_dependents = ordered
                .iter()
                .filter(|path| !changed_only.contains(path.as_str()))
                .cloned()
                .collect();
            ordered.retain(|path| changed_only.contains(path.as_str()));
            affected_rows = changed_rows;
            over_budget = false;
        }
    }
    if over_budget && !batched {
        // No full-build fallback for a valid graph (02.3, ruled 4 Dec): a delta too large for one
        // partial refresh is applied in bounded batches staged in one transaction and published
        // once (#635).
        // A record with no hash is given its stored one when a batch rewrites its file, so the
        // batches compare and seal every file with its real hash.
        let source_files = if discovered {
            discovered_files
        } else {
            explicit_identity(
                &view,
                root,
                event_kind,
                &paths,
                rename_to.as_deref(),
                &observed,
            )?
            .2
        };
        drop(view);
        return incremental_batches(
            request,
            context,
            root,
            db_path,
            source_files,
            changed_paths,
            repair_set,
        );
    }
    if over_budget {
        drop(view);
        let mut error = BlueprintError::new(
            "blueprint_incremental_deferred_memory_budget",
            "one refresh batch is above the partial-refresh budget; refresh deferred, stored generation preserved",
        );
        error.details = Some(json!({
            "preservedGeneration": true, "trigger": "delta too large for a partial refresh",
            "detail": {"affectedFiles": ordered.len(), "affectedRows": affected_rows, "totalFiles": after_total},
            "generationId": stored.generation_id, "complete": stored.complete, "storedRows": stored_rows,
        }));
        return Err(error);
    }

    // A target the refresh rewrites without observing it (a referrer or a re-derived file) is an
    // identity record with no hash; its delta carries its stored one, read for these paths only.
    // A discovered record that already carries a hash is the scan's and is left as it is.
    let mut hashed_targets: HashMap<String, graph::FileRecord> = HashMap::new();
    for target in &ordered {
        if observed.contains_key(target) || !after_paths.contains(target) {
            continue;
        }
        if provider_file_map
            .get(target.as_str())
            .is_some_and(|file| !file.content_hash.is_empty())
        {
            continue;
        }
        if let Some(hash) = view.file_hash(target)? {
            hashed_targets.insert(target.clone(), identity_file_record(root, target, &hash));
        }
    }
    let file_record_of = |target: &String| -> Option<&graph::FileRecord> {
        hashed_targets
            .get(target)
            .or_else(|| observed.get(target))
            .or_else(|| provider_file_map.get(target.as_str()).copied())
    };
    let changed_set: HashSet<&str> = changed_paths.iter().map(String::as_str).collect();
    let mut target_events = HashMap::new();
    for target in &ordered {
        context.check()?;
        let target_file = file_record_of(target);
        let is_old_rename = event_kind == EventKind::Rename && target == &paths[0];
        let target_event = if is_old_rename || !after_paths.contains(target) {
            EventKind::Delete
        } else if !before_paths.contains(target) {
            EventKind::Create
        } else if changed_set.contains(target.as_str())
            && !rederived.contains(target)
            && !forced_repair.contains(target)
        {
            event_kind
        } else {
            EventKind::Repair
        };
        if target_event != EventKind::Delete && target_file.is_none() {
            return Err(unsupported(&format!(
                "source facts unavailable for {target}"
            )));
        }
        target_events.insert(target.clone(), target_event);
    }
    log.mark("targets", ordered.len() as u64);

    let build_facts = |target: &String| -> Result<graph::FileFacts, BlueprintError> {
        if changed_set.contains(target.as_str()) {
            // Cross-file calls are resolved once below against the post-change symbol set.
            // The crate roots are read once per refresh, and only for a Rust file.
            let crates = target
                .ends_with(".rs")
                .then(|| graph::rust_crates::RustCrates::shared(&rust_crates, after_paths));
            graph::build_file_facts_over(
                root,
                target,
                observed
                    .get(target)
                    .or_else(|| provider_file_map.get(target.as_str()).copied()),
                after_paths,
                &[],
                &context.cancellation,
                crates,
            )
            .map_err(|error| match error {
                graph::GraphError::Cancelled if context.cancellation.deadline_expired() => {
                    BlueprintError::deadline()
                }
                graph::GraphError::Cancelled => BlueprintError::cancelled(),
                error => BlueprintError::new("blueprint_incremental_failed", error.to_string()),
            })?
            .ok_or_else(|| unsupported(&format!("source facts unavailable for {target}")))
        } else {
            view.facts(target)?.ok_or_else(|| {
                unsupported(&format!("stored source facts unavailable for {target}"))
            })
        }
    };
    let mut facts_by_path: HashMap<String, graph::FileFacts> = HashMap::new();
    // The changed files first: their surface decides which referrers still need a rewrite.
    for target in ordered
        .iter()
        .filter(|target| changed_set.contains(target.as_str()))
    {
        context.check()?;
        if target_events[target] == EventKind::Delete {
            continue;
        }
        facts_by_path.insert(target.clone(), build_facts(target)?);
    }

    // Surface hash (02.1): a changed file whose definitions' names, kinds, visibility and
    // signatures are as stored leaves every dependent as it was, so its referrers are not
    // re-resolved and its names do not enter the name-transition check below. Source text is read
    // only for code files; anything else, and any file with no stored hash, counts as changed.
    let mut hydrated: HashMap<String, graph::FileRecord> = HashMap::new();
    let mut surface_snapshots: HashMap<String, crate::surface_hash::SurfaceSnapshot> =
        HashMap::new();
    let mut surface_unchanged: HashSet<String> = HashSet::new();
    let mut surface_names: HashSet<String> = HashSet::new();
    for path in &changed_paths {
        let Some(facts) = facts_by_path.get(path) else {
            continue;
        };
        if !graph::is_code_path(path) {
            continue;
        }
        if !observed.contains_key(path) && !hydrated.contains_key(path) {
            if let Some(file) = stable_explicit_file(root, path)? {
                hydrated.insert(path.clone(), file);
            }
        }
        let text = observed
            .get(path)
            .or_else(|| hydrated.get(path))
            .and_then(|file| file.text.as_deref());
        let snapshot = crate::surface_hash::compute(path, &facts.nodes, text);
        if before_paths.contains(path) {
            let stored_names = view.symbol_names(path)?;
            let diff = crate::surface_hash::diff(
                view.surface_hash(path)?.as_deref(),
                view.surface_symbols(path)?.as_ref(),
                &stored_names,
                &snapshot,
            );
            let kept: HashSet<&str> = std::iter::once(facts.file.id.as_str())
                .chain(facts.nodes.iter().map(|node| node.id.as_str()))
                .collect();
            let ids_stable = view
                .node_ids(path)?
                .iter()
                .all(|id| kept.contains(id.as_str()));
            let symbols = facts
                .nodes
                .iter()
                .filter(|node| node.kind == "symbol")
                .count();
            if diff.unchanged && ids_stable && symbols == stored_names.len() {
                surface_unchanged.insert(path.clone());
            } else {
                surface_names.extend(diff.names);
            }
        }
        surface_snapshots.insert(path.clone(), snapshot);
    }
    if !surface_unchanged.is_empty() {
        let needed: HashSet<&str> = changed_paths
            .iter()
            .filter(|path| !surface_unchanged.contains(*path))
            .filter_map(|path| referrers_of.get(path))
            .flatten()
            .map(String::as_str)
            .collect();
        ordered
            .retain(|path| changed_set.contains(path.as_str()) || needed.contains(path.as_str()));
        let kept_paths: HashSet<&str> = ordered.iter().map(String::as_str).collect();
        target_events.retain(|path, _| kept_paths.contains(path.as_str()));
    }
    log.mark("surface", surface_unchanged.len() as u64);

    for target in &ordered {
        context.check()?;
        if facts_by_path.contains_key(target) || target_events[target] == EventKind::Delete {
            continue;
        }
        facts_by_path.insert(target.clone(), build_facts(target)?);
    }
    log.mark("facts", facts_by_path.len() as u64);

    // A call resolves only when exactly one symbol carries its name, so a change matters to other
    // files only where it moved a name across that boundary (none to one, one to two, two to one,
    // one to none). Count each changed name before and after, over the symbols the change did not
    // touch, and find the files whose stored edges name those transitions.
    let mut in_changed_before: HashMap<String, usize> = HashMap::new();
    for path in changed_paths
        .iter()
        .filter(|path| !surface_unchanged.contains(*path))
    {
        for name in view.symbol_names(path)? {
            *in_changed_before.entry(name).or_default() += 1;
        }
    }
    let mut in_changed_after: HashMap<String, usize> = HashMap::new();
    for (path, facts) in &facts_by_path {
        if !changed_set.contains(path.as_str()) || surface_unchanged.contains(path) {
            continue;
        }
        for node in &facts.nodes {
            if let (true, Some(name)) = (node.kind == "symbol", node.name.as_ref()) {
                *in_changed_after.entry(name.clone()).or_default() += 1;
            }
        }
    }
    let moved_names: HashSet<String> = in_changed_before
        .keys()
        .chain(in_changed_after.keys())
        .filter(|name| in_changed_before.get(*name) != in_changed_after.get(*name))
        .cloned()
        .collect();
    // The names of a changed surface re-resolve their referrers whether or not a count moved
    // (`surface_hash::plan_resolve_set`'s rule): the resolver order (02.6) binds through a file's
    // imports and definitions, which a count of candidates does not capture.
    let mut transition_names: HashSet<String> = surface_names;
    if !moved_names.is_empty() {
        let others = view.symbols_named(&moved_names)?;
        for name in &moved_names {
            let untouched = others.get(name).map_or(0, |entries| {
                entries
                    .iter()
                    .filter(|(_, path, _)| {
                        !changed_set.contains(path.as_str()) || surface_unchanged.contains(path)
                    })
                    .count()
            });
            let before = untouched + in_changed_before.get(name).copied().unwrap_or(0);
            let after = untouched + in_changed_after.get(name).copied().unwrap_or(0);
            if before != after && !(before >= 2 && after >= 2) {
                transition_names.insert(name.clone());
            }
        }
    }
    let created: HashSet<String> = target_events
        .iter()
        .filter(|(path, event)| **event == EventKind::Create && facts_by_path.contains_key(*path))
        .map(|(path, _)| path.clone())
        .collect();
    let mut late_dependents = Vec::new();
    let module_index = crate::module_resolution::JsPathIndex::new(root, after_paths);
    let already_deferred: HashSet<String> = deferred_dependents.iter().cloned().collect();
    for dependent in view.reference_dependents(
        &transition_names,
        &created,
        after_paths,
        Some(&module_index),
    )? {
        if target_events.contains_key(&dependent)
            || already_deferred.contains(&dependent)
            || !before_paths.contains(&dependent)
            || !after_paths.contains(&dependent)
        {
            continue;
        }
        affected_rows = affected_rows.saturating_add(view.rows_for_path(&dependent)?);
        late_dependents.push(dependent);
    }
    if !refresh_fits(affected_rows) {
        // No full-build fallback for a valid graph (02.3, #2014).
        // Apply the changed files and their referrers now, and record the late dependents in the
        // same transaction; bounded repair batches clear them after the commit.
        deferred_dependents.append(&mut late_dependents);
    }
    deferred_dependents.sort();
    deferred_dependents.dedup();
    for dependent in late_dependents {
        context.check()?;
        target_events.insert(dependent.clone(), EventKind::Repair);
        let facts = view.facts(&dependent)?.ok_or_else(|| {
            unsupported(&format!("stored source facts unavailable for {dependent}"))
        })?;
        facts_by_path.insert(dependent.clone(), facts);
        // A dependent is rewritten without being observed: its delta carries its stored hash.
        if !observed.contains_key(&dependent)
            && provider_file_map
                .get(dependent.as_str())
                .is_none_or(|file| file.content_hash.is_empty())
        {
            if let Some(hash) = view.file_hash(&dependent)? {
                hashed_targets.insert(
                    dependent.clone(),
                    identity_file_record(root, &dependent, &hash),
                );
            }
        }
        ordered.push(dependent);
    }
    ordered.sort();
    log.mark("dependents", ordered.len() as u64);

    // Resolution index: only the symbols the rebuilt files call by name, the rebuilt files' own
    // symbols, and file identity. Stand-ins carry id, kind, name and path; nothing else reads them.
    let mut call_names = HashSet::new();
    for facts in facts_by_path.values() {
        for edge in &facts.edges {
            if edge.kind != "CALLS" {
                continue;
            }
            if let Some(name) = edge
                .evidence
                .first()
                .and_then(|evidence| evidence.get("callName"))
                .and_then(Value::as_str)
            {
                call_names.insert(name.to_owned());
            }
        }
    }
    let mut stand_ins: Vec<crate::model::GraphNode> = Vec::new();
    for (name, entries) in view.symbols_named(&call_names)? {
        for (id, path, labels) in entries {
            if !target_events.contains_key(&path) {
                stand_ins.push(identity_symbol_stub(id, name.clone(), path, labels));
            }
        }
    }
    for facts in facts_by_path.values() {
        for node in &facts.nodes {
            if let (true, Some(name), Some(path)) = (
                node.kind == "symbol",
                node.name.as_ref(),
                node.path.as_ref(),
            ) {
                stand_ins.push(identity_symbol_stub(
                    node.id.clone(),
                    name.clone(),
                    path.clone(),
                    graph::node_labels(node),
                ));
            }
        }
    }
    // Stored facts of an unchanged referrer still name nodes the delta deletes, renames or
    // replaces away. A source rebuild would leave those edges unresolved, so reset them here;
    // otherwise the rewrite re-inserts a resolved edge to a missing node, whatever the write order.
    let mut vanished: HashSet<String> = HashSet::new();
    for path in &changed_paths {
        let kept: HashSet<&str> = facts_by_path
            .get(path)
            .map(|facts| {
                std::iter::once(facts.file.id.as_str())
                    .chain(facts.nodes.iter().map(|node| node.id.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        for id in view.node_ids(path)? {
            if !kept.contains(id.as_str()) {
                vanished.insert(id);
            }
        }
    }
    if !vanished.is_empty() {
        for (path, facts) in facts_by_path.iter_mut() {
            if changed_set.contains(path.as_str()) {
                continue;
            }
            facts.edges.retain(|edge| {
                !(crate::framework_refresh::is_framework_edge(edge)
                    && edge
                        .target
                        .as_deref()
                        .is_some_and(|target| vanished.contains(target)))
            });
            for edge in facts.edges.iter_mut() {
                if edge.kind != "CALLS"
                    && edge
                        .target
                        .as_deref()
                        .is_some_and(|target| vanished.contains(target))
                {
                    graph::unresolve_edge(edge);
                }
            }
        }
    }
    let dependent_repairs = (!deferred_dependents.is_empty()).then(|| {
        let mut vanished = vanished.iter().cloned().collect::<Vec<_>>();
        vanished.sort();
        crate::store_delta::DependentRepairsUpdate {
            add: crate::store_delta::DependentRepairs {
                paths: deferred_dependents.clone(),
                vanished,
            },
            done: Vec::new(),
        }
    });
    let resolution_index = graph::symbol_index(stand_ins.iter());
    for facts in facts_by_path.values_mut() {
        graph::resolve_file_facts_edges_in(
            facts,
            &resolution_index,
            Some(&module_index),
            after_paths,
        );
    }
    log.mark("resolve", facts_by_path.len() as u64);
    // Hierarchy, overrides and tests edges are owned by the file that declares them and are
    // maintained by the same delta (02.2); they no longer wait for a full build.
    let mut structural: HashMap<String, FactBatch> = HashMap::new();
    let mut enriched: HashMap<String, Vec<crate::model::GraphNode>> = HashMap::new();
    {
        let connection = view.connection();
        for (path, facts) in &facts_by_path {
            if !changed_set.contains(path.as_str()) {
                continue;
            }
            // A discovered change set carries digest-only records; the structural pass reads the
            // file's own text.
            let Some(file) = observed.get(path).or_else(|| hydrated.get(path)) else {
                continue;
            };
            let (edges, nodes) = crate::file_structure::structural_edges_for_file(
                connection,
                file,
                &facts.nodes,
                &facts.edges,
            )?;
            if !nodes.is_empty() {
                enriched.insert(path.clone(), nodes);
            }
            if !edges.is_empty() {
                structural.insert(path.clone(), crate::file_structure::structural_batch(edges));
            }
        }
    }
    // The pass's enrichment of the file's own symbols replaces the rebuilt rows' evidence, so a
    // refreshed row equals a full build's (rightkit#2298).
    for (path, nodes) in enriched {
        if let Some(facts) = facts_by_path.get_mut(&path) {
            let by_id: HashMap<&str, &crate::model::GraphNode> =
                nodes.iter().map(|node| (node.id.as_str(), node)).collect();
            for node in facts.nodes.iter_mut() {
                if let Some(replacement) = by_id.get(node.id.as_str()) {
                    node.evidence = replacement.evidence.clone();
                }
            }
        }
    }
    let mut framework: HashMap<String, FactBatch> = HashMap::new();
    {
        let scope: Vec<String> = facts_by_path
            .keys()
            .filter(|path| changed_set.contains(path.as_str()))
            .cloned()
            .collect();
        if !scope.is_empty() {
            let mut files = Vec::with_capacity(scope.len());
            for path in &scope {
                match observed.get(path).or_else(|| hydrated.get(path)) {
                    Some(file) => files.push(file.clone()),
                    None => {
                        if let Some(file) = stable_explicit_file(root, path)? {
                            files.push(file);
                        }
                    }
                }
            }
            let read = |path: &str| -> Option<graph::FileRecord> {
                observed
                    .get(path)
                    .or_else(|| hydrated.get(path))
                    .cloned()
                    .or_else(|| stable_explicit_file(root, path).ok().flatten())
            };
            framework = crate::framework_refresh::batches(
                view.connection(),
                &mut facts_by_path,
                &scope,
                &files,
                &read,
            )?;
        }
    }
    log.mark("framework", framework.len() as u64);
    // The providers ask the file set while the view is open; their batches are made here.
    let mut provider_by_target: HashMap<String, Vec<FactBatch>> = HashMap::new();
    for target in &ordered {
        context.check()?;
        if target_events[target] == EventKind::Delete || !changed_set.contains(target.as_str()) {
            continue;
        }
        // Providers read the file itself; a digest-only scan record carries no bytes.
        let reread;
        let provider_file: &graph::FileRecord =
            match observed.get(target).or_else(|| hydrated.get(target)) {
                Some(file) => file,
                None => {
                    reread = stable_explicit_file(root, target)?.ok_or_else(|| {
                        unsupported(&format!("source facts unavailable for {target}"))
                    })?;
                    &reread
                }
            };
        provider_by_target.insert(
            target.clone(),
            provider_batches_for_path(root, provider_file, after_paths)?,
        );
    }
    before_files.check()?;
    after_files.check()?;
    drop(view);

    let file_record_of = |target: &String| -> Option<&graph::FileRecord> {
        hashed_targets
            .get(target)
            .or_else(|| observed.get(target))
            .or_else(|| provider_file_map.get(target.as_str()).copied())
    };
    let mut deltas = Vec::with_capacity(ordered.len() + noop_paths.len());
    for target in &ordered {
        context.check()?;
        let target_file = file_record_of(target);
        let mut provider_batches = provider_by_target.remove(target).unwrap_or_default();
        if let Some(batch) = structural.remove(target) {
            provider_batches.push(batch);
        }
        if let Some(batch) = framework.remove(target) {
            provider_batches.push(batch);
        }
        // Raw reference rows (02.6) follow the file's own facts: the delta replaces the file's old
        // rows, and the calls the resolver bound are marked resolved.
        let refs = (target_events[target] != EventKind::Delete
            && changed_set.contains(target.as_str()))
        .then(|| {
            let text = observed
                .get(target)
                .or_else(|| hydrated.get(target))
                .and_then(|file| file.text.as_deref());
            let resolved_names = facts_by_path
                .get(target)
                .map(|facts| {
                    facts
                        .edges
                        .iter()
                        .filter(|edge| edge.kind == "CALLS" && edge.target.is_some())
                        .filter_map(|edge| {
                            edge.evidence
                                .first()
                                .and_then(|evidence| evidence.get("callName"))
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .collect()
                })
                .unwrap_or_default();
            crate::ref_rows::RefUpdate {
                rows: text
                    .map_or_else(Vec::new, |text| crate::ref_rows::extract_refs(target, text)),
                resolved_names,
            }
        });
        let mut delta = file_delta_from_graph(
            target,
            target_events[target],
            facts_by_path.remove(target),
            target_file,
            provider_batches,
            source_clock,
            &source_hash,
            config_digest.clone(),
            observation.clone(),
            request,
        )?;
        delta.surface_hash = surface_snapshots
            .get(target)
            .map(|snapshot| snapshot.hash.clone());
        delta.surface_symbols = surface_snapshots
            .get(target)
            .and_then(|snapshot| snapshot.stored_symbols());
        delta.refs = refs;
        deltas.push(delta);
    }
    for path in &noop_paths {
        deltas.push(file_delta_from_graph(
            path,
            event_kind,
            None,
            observed.get(path),
            Vec::new(),
            source_clock,
            &source_hash,
            config_digest.clone(),
            observation.clone(),
            request,
        )?);
    }
    // Deletes first, then upserts, so the outcome does not depend on path order.
    deltas.sort_by_key(|delta| !matches!(delta.event_kind, EventKind::Delete));
    log.mark("deltas", deltas.len() as u64);
    context.check()?;
    let apply_options = ApplyOptions {
        cancellation: Some(context.cancellation.clone()),
        dependent_repairs,
        ..ApplyOptions::default()
    };
    match mode {
        RefreshMode::Whole => {
            let mut connection = open_store(db_path)?;
            connection.set_prepared_statement_cache_capacity(128);
            let transaction = connection
                .transaction()
                .map_err(|error| store_error(StoreError::Sqlite(error)))?;
            delta_store::apply_file_deltas_on(&transaction, &deltas, &apply_options)
                .map_err(|error| delta_error(context, error))?;
            if let (Some(aggregate), false) = (&source_aggregate, deltas.is_empty()) {
                crate::refresh_view::write_source_aggregate(&transaction, aggregate)?;
            }
            transaction
                .commit()
                .map_err(|error| store_error(StoreError::Sqlite(error)))?;
        }
        RefreshMode::Staged(stage) => {
            delta_store::apply_file_deltas_on(&stage.conn, &deltas, &apply_options)
                .map_err(|error| delta_error(context, error))?;
            if let (Some(aggregate), false) = (&source_aggregate, deltas.is_empty()) {
                crate::refresh_view::write_source_aggregate(&stage.conn, aggregate)?;
            }
            if stage.capture.get() {
                let source_aggregate = source_aggregate
                    .as_ref()
                    .filter(|_| !deltas.is_empty())
                    .map(crate::refresh_view::SourceAggregate::to_value);
                *stage.captured.borrow_mut() = Some(crate::refresh_progress::BatchOutput {
                    deltas,
                    dependent_repairs: apply_options.dependent_repairs.clone(),
                    source_aggregate,
                    deferred: deferred_dependents.len(),
                    invalidated: ordered.clone(),
                });
            }
        }
    }
    log.mark("apply", 0);
    let published = Published {
        deferred: deferred_dependents.len(),
        reused: (after_total as usize).saturating_sub(ordered.len()),
        invalidated: ordered,
    };
    if let RefreshMode::Staged(stage) = mode {
        // The stage's single commit publishes this batch with the others; repairs and the
        // response follow it.
        stage
            .deferred
            .set(stage.deferred.get() + published.deferred);
        stage.invalidated.borrow_mut().extend(published.invalidated);
        return Ok(Value::Null);
    }
    finish_incremental(request, context, root, db_path, &log, published)
}

fn normalize_digest(value: &str) -> String {
    if value.starts_with("xxh128:") {
        value.to_owned()
    } else {
        format!("xxh128:{value}")
    }
}

/// True when a path the event says is there is one the scan leaves out (gone again, unreadable, over
/// the size limit) while the store still holds it, or is the new name of a rename. The path-scoped
/// refresh has no answer for these, and an event it refuses is replayed for ever.
fn names_left_out_source(
    request: &BlueprintRequest,
    root: &Path,
    view: &RefreshView,
    pending: &[Value],
) -> Result<bool, BlueprintError> {
    let kind = parse_event_kind(request);
    if kind == Some(EventKind::Delete) {
        return Ok(false);
    }
    let mut named = pending
        .iter()
        .filter_map(Value::as_str)
        .map(graph::normalize_path);
    if kind == Some(EventKind::Rename) {
        let target = request
            .input
            .get("renameTo")
            .and_then(Value::as_str)
            .map(graph::normalize_path)
            .or_else(|| named.next_back());
        return match target {
            Some(path) => Ok(stable_explicit_file(root, &path)?.is_none()),
            None => Ok(false),
        };
    }
    for path in named {
        // A new file that may not be read is not gone either: discovery names it unread.
        if read_denied(&root.join(&path))
            || view.file_hash(&path)?.is_some() && stable_explicit_file(root, &path)?.is_none()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The file's record, or `None` for a path the full scan has no file for: gone, a folder now,
/// unreadable, over the size limit, or code that is not text.
fn stable_explicit_file(
    root: &Path,
    path: &str,
) -> Result<Option<graph::FileRecord>, BlueprintError> {
    let absolute = root.join(path);
    // Waits out a refusal that passes; the read below answers for the file.
    let _ = crate::watch::DeniedRetry::new().read(|| fs::File::open(&absolute));
    let read = match stable_read_with_limit(&absolute, MAX_SOURCE_FILE_BYTES) {
        Ok(read) => read,
        Err(StableReadError::TooLarge { .. }) => return Ok(None),
        Err(StableReadError::Io(error))
            if crate::watch::unreadable(&error) || absolute.is_dir() =>
        {
            return Ok(None)
        }
        Err(error) => {
            return Err(BlueprintError::new(
                "blueprint_incremental_read_failed",
                format!("{path}: {error}"),
            ))
        }
    };
    if read.unstable {
        return Err(BlueprintError::new(
            "blueprint_incremental_unstable",
            format!("source changed during stable read: {path}"),
        ));
    }
    if graph::is_code_path(path) && read.bytes.contains(&0) {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&read.bytes).into_owned();
    Ok(Some(graph::FileRecord {
        path: path.to_owned(),
        absolute_path: absolute,
        size: read.bytes.len() as u64,
        bytes: read.bytes,
        content_hash: read.content_digest.clone(),
        semantic_content_hash: read.content_digest,
        text: Some(text),
    }))
}

fn provider_batches_for_path(
    root: &Path,
    file: &graph::FileRecord,
    file_map: &dyn graph::FileLookup,
) -> Result<Vec<FactBatch>, BlueprintError> {
    let path = file.path.as_str();
    let one_file = [file.clone()];
    let context = crate::providers::ProviderContext {
        repo_root: root,
        files: &one_file,
        file_map,
    };
    let mut batches = Vec::new();
    for descriptor in crate::providers::registry() {
        let output = (descriptor.run)(&context);
        let nodes = output
            .nodes
            .into_iter()
            .filter(|node| node.path.as_deref() == Some(path))
            .collect::<Vec<_>>();
        let edges = output
            .edges
            .into_iter()
            .filter(|edge| {
                edge.evidence
                    .iter()
                    .any(|evidence| evidence.get("path").and_then(Value::as_str) == Some(path))
            })
            .collect::<Vec<_>>();
        if nodes.is_empty() && edges.is_empty() {
            continue;
        }
        let provider_version = nodes
            .iter()
            .flat_map(|node| node.evidence.iter())
            .chain(edges.iter().flat_map(|edge| edge.evidence.iter()))
            .find_map(|evidence| evidence.get("providerVersion").and_then(Value::as_str))
            .unwrap_or(graph::PROVIDER_VERSION);
        batches.push(FactBatch {
            provider_id: descriptor.id.to_owned(),
            provider_version: provider_version.to_owned(),
            nodes: nodes
                .into_iter()
                .map(|node| graph::node_store_value(&node))
                .collect(),
            edges: edges
                .into_iter()
                .filter_map(|edge| serde_json::to_value(edge).ok())
                .collect(),
            dependencies: Vec::new(),
        });
    }
    Ok(batches)
}

/// The source observation a delta seals with its rows.
fn delta_source_observation(
    request: &BlueprintRequest,
    observation: Option<&crate::git_source_observation::GitSourceObservation>,
) -> Value {
    json!({"sourceClock": request.input.get("sourceClock"), "eventKind": request.input.get("eventKind"), "paths": request.input.get("paths"), "head": observation.map(|value| value.head.clone()), "dirty": observation.map(|value| value.dirty), "statusDigest": observation.map(|value| value.status_digest.clone()), "sealedAtUnixMs": now_unix_ms()})
}

#[allow(clippy::too_many_arguments)] // mirrors the delta record fields; a wrapper struct would not simplify callers
fn file_delta_from_graph(
    path: &str,
    event_kind: EventKind,
    facts: Option<graph::FileFacts>,
    file: Option<&graph::FileRecord>,
    provider_batches: Vec<FactBatch>,
    source_clock: i64,
    source_hash: &str,
    config_digest: Option<String>,
    observation: Option<crate::git_source_observation::GitSourceObservation>,
    request: &BlueprintRequest,
) -> Result<FileDelta, BlueprintError> {
    let mut delta = FileDelta {
        path: path.to_owned(),
        event_kind,
        source_clock: Some(source_clock),
        content_digest: file.map(|file| file.content_hash.clone()),
        size: file.map(|file| file.size as i64),
        source_hash: Some(source_hash.to_owned()),
        config_digest,
        source_observation: Some(delta_source_observation(request, observation.as_ref())),
        mtime_ms: file.and_then(|file| crate::inventory_check::mtime_ms(&file.absolute_path)),
        ..FileDelta::default()
    };
    if let Some(facts) = facts {
        let mut nodes = Vec::with_capacity(facts.nodes.len() + 1);
        nodes.push(graph::node_store_value(&facts.file));
        nodes.extend(facts.nodes.iter().map(graph::node_store_value));
        let dependencies = facts
            .edges
            .iter()
            .filter_map(|edge| {
                let target = edge.target.as_deref()?.strip_prefix("file:")?;
                let reason = match edge.kind.as_str() {
                    "IMPORTS" | "IMPORT" => "import",
                    "CALLS" | "CALL" => "call",
                    "ROUTES" | "ROUTE" => "route",
                    "SCHEMA" | "SCHEMAS" => "schema",
                    "CONFIG" | "CONFIGURES" => "config",
                    "MANIFEST" | "MANIFESTS" => "manifest",
                    _ => "schema",
                };
                Some((target.to_owned(), path.to_owned(), reason.to_owned()))
            })
            .collect();
        delta.content_digest = Some(facts.content_digest);
        delta.file_report =
            Some(serde_json::to_value(facts.report).map_err(|error| {
                BlueprintError::new("blueprint_delta_failed", error.to_string())
            })?);
        // This batch is the merged replacement for one source path. An empty
        // provider id deliberately selects all prior owners, including
        // lexical/tree-sitter rows created by complete construction, so a
        // repair cannot leave stale facts from another provider behind.
        delta.fact_batches.push(FactBatch {
            provider_id: String::new(),
            provider_version: graph::PROVIDER_VERSION.into(),
            nodes,
            edges: facts
                .edges
                .into_iter()
                .filter_map(|edge| serde_json::to_value(edge).ok())
                .collect(),
            dependencies,
        });
        delta.fact_batches.extend(provider_batches);
    }
    Ok(delta)
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum VerifiedConstructionReason {
    GraphMissing,
    UnrecoverableCorruption,
    /// The store was written by a newer schema than this build supports. It is
    /// set aside and rebuilt fresh (#482).
    NewerSchema,
    /// The persisted graph was built by an older graph schema or a different
    /// provider than this build supports. The graph is a rebuildable index, so
    /// it is set aside and rebuilt fresh (#482).
    IncompatibleGeneration,
}

impl VerifiedConstructionReason {
    fn code(self) -> &'static str {
        match self {
            Self::GraphMissing => "graph_missing",
            Self::UnrecoverableCorruption => "unrecoverable_corruption",
            Self::NewerSchema => "newer_schema",
            Self::IncompatibleGeneration => "incompatible_generation",
        }
    }
}

/// Owner-only construction authorization. Caller-provided reason/flags are
/// ignored; filesystem, SQLite & generation evidence decide eligibility.
pub(crate) fn verified_construction_reason(
    db_path: &Path,
) -> Result<Option<VerifiedConstructionReason>, BlueprintError> {
    if !db_path.is_file() {
        return Ok(Some(VerifiedConstructionReason::GraphMissing));
    }
    let mut older_schema = false;
    match store::open_store_read_only(db_path).and_then(|connection| {
        let version = store::current_schema_version(&connection)?;
        // A store written by an older schema is replaced, never upgraded in place (01.1).
        older_schema = version > 0 && version < crate::migrations::SCHEMA_VERSION;
        if version > crate::migrations::SCHEMA_VERSION {
            return Err(StoreError::Migration(
                crate::migrations::MigrationError::UnsupportedVersion(version as i64),
            ));
        }
        drop(connection);
        let connection = store::open_store_read_only(db_path)?;
        // Schema and provider identity live in the sealed envelope; reading the
        // whole graph here held a full second copy per root (#635).
        store::read_generation_envelope(&connection)
    }) {
        Ok(Some(_)) if older_schema => {
            stderr_line!(
                "blueprint store.older_schema: persisted store schema is older than supported {}; setting the store aside and rebuilding",
                crate::migrations::SCHEMA_VERSION
            );
            Ok(Some(VerifiedConstructionReason::IncompatibleGeneration))
        }
        Ok(Some(generation)) => {
            // Missing or unparseable schema/provider metadata is never defaulted
            // to the current values: it is incompatible and rebuilt (#482).
            let graph_schema = generation.schema_version;
            let provider_meta = generation.provider.as_ref().and_then(|value| {
                Some((value.get("id")?.as_str()?, value.get("version")?.as_str()?))
            });
            if let Some(persisted) = graph_schema.filter(|v| *v > graph::GRAPH_SCHEMA_VERSION) {
                stderr_line!(
                    "blueprint store.newer_schema: persisted graph schema {persisted} is newer than supported {}; setting the store aside and rebuilding",
                    graph::GRAPH_SCHEMA_VERSION
                );
                return Ok(Some(VerifiedConstructionReason::NewerSchema));
            }
            let compatible = matches!(
                (graph_schema, provider_meta),
                (Some(schema), Some((provider, provider_version)))
                    if schema == graph::GRAPH_SCHEMA_VERSION
                        && provider == "native-rust"
                        && provider_version == graph::PROVIDER_VERSION
            );
            if !compatible {
                stderr_line!(
                    "blueprint store.incompatible_generation: persisted graph schema/provider {graph_schema:?}/{provider_meta:?} is missing, unreadable or differs from supported {}/native-rust@{}; setting the store aside and rebuilding",
                    graph::GRAPH_SCHEMA_VERSION, graph::PROVIDER_VERSION
                );
                return Ok(Some(VerifiedConstructionReason::IncompatibleGeneration));
            }
            // A batched build's seed is not a generation: the build that sealed it is either still
            // running, and `build_and_publish` waits for its lease, or gone, and is built again.
            if is_build_seed(generation.source_observation.as_ref()) {
                return Ok(Some(VerifiedConstructionReason::GraphMissing));
            }
            Ok(None)
        }
        Ok(None) => Ok(Some(VerifiedConstructionReason::UnrecoverableCorruption)),
        Err(StoreError::Migration(crate::migrations::MigrationError::UnsupportedVersion(
            version,
        ))) if version > crate::migrations::SCHEMA_VERSION as i64 => {
            stderr_line!(
                "blueprint store.newer_schema: persisted schema version {version} is newer than supported {}; setting the store aside and rebuilding",
                crate::migrations::SCHEMA_VERSION
            );
            Ok(Some(VerifiedConstructionReason::NewerSchema))
        }
        Err(StoreError::Sqlite(error)) if error.to_string().contains("file is not a database") => {
            Ok(Some(VerifiedConstructionReason::UnrecoverableCorruption))
        }
        // A build killed between creating the file and committing its schema leaves this.
        Err(StoreError::Migration(crate::migrations::MigrationError::Sqlite(error)))
            if error.to_string().contains("no such table: meta") =>
        {
            Ok(Some(VerifiedConstructionReason::UnrecoverableCorruption))
        }
        Err(error) => Err(store_error(error)),
    }
}

/// A Build/Refresh with no explicit change set whose sealed source observation
/// equals the live HEAD and worktree fingerprint has nothing to apply: answer
/// from the envelope and row counts without materialising the graph (#635).
fn unchanged_generation_response(
    request: &BlueprintRequest,
    root: &Path,
    db_path: &Path,
) -> Result<Option<Value>, BlueprintError> {
    let explicit_paths = request
        .input
        .get("paths")
        .and_then(Value::as_array)
        .is_some_and(|paths| paths.iter().any(|path| path.as_str() != Some(".git/HEAD")));
    if explicit_paths {
        return Ok(None);
    }
    let Some(live) = crate::git_source_observation::git_source_observation(&root.to_string_lossy())
    else {
        return Ok(None);
    };
    let status = post_apply_status(db_path)?;
    let sealed_matches = status.complete
        && status
            .source_observation
            .get("head")
            .and_then(Value::as_str)
            == Some(live.head.as_str())
        && status
            .source_observation
            .get("dirty")
            .and_then(Value::as_bool)
            == Some(live.dirty)
        && status
            .source_observation
            .get("statusDigest")
            .and_then(Value::as_str)
            == Some(live.status_digest.as_str());
    if !sealed_matches {
        return Ok(None);
    }
    let connection = store::open_store_read_only(db_path).map_err(store_error)?;
    let (nodes, edges) = store::stored_graph_rows(&connection).map_err(store_error)?;
    drop(connection);
    bounded_generation_response(
        request,
        json!({
            "schemaVersion":1,"operation":request.method.as_str(),"state":"fresh","refreshMode":"incremental_noop",
            "generationId":status.generation_id,"repoRoot":root.to_string_lossy(),"storePath":db_path.to_string_lossy(),
            "sourceHash":status.source_hash,"complete":status.complete,"truncationReasons":status.truncation_reasons,
            "counts":{"nodes":nodes,"edges":edges,"files":status.files},
            "sourceObservation":status.source_observation
        }),
    )
    .map(Some)
}

/// Node and edge rows of the store at `db_path`, when it opens and can be counted. A missing or
/// unreadable store has no count.
fn countable_rows(db_path: &Path) -> Option<u64> {
    if !db_path.is_file() {
        return None;
    }
    let connection = store::open_store_read_only(db_path).ok()?;
    let (nodes, edges) = store::stored_graph_rows(&connection).ok()?;
    Some(nodes.saturating_add(edges))
}

/// A missing, incompatible or corrupt store is rebuilt in process, in bounded batches whenever the
/// tree is large or its graph would not fit the full-build budget. An incomplete scan cannot be
/// batched and builds the whole graph; when its estimated `rows` (the stored rows, or
/// `NEW_FILE_ROW_ESTIMATE` a scanned file, whichever is larger) exceed the full-build budget, the
/// rebuild is deferred with the typed error naming the scan's truncation reasons, and any stored
/// generation is left in place.
fn defer_oversized_rebuild(
    rows: u64,
    preserved_generation: bool,
    truncation_reasons: &[String],
) -> Result<(), BlueprintError> {
    if crate::memory::full_graph_fits(rows) {
        return Ok(());
    }
    let mut error = BlueprintError::new(
        "blueprint_incremental_deferred_memory_budget",
        format!(
            "rebuild from an incomplete scan of about {rows} rows needs about {} MiB, above the {} MiB budget; deferred until the scan is complete ({})",
            crate::memory::estimated_graph_bytes(rows) / (1024 * 1024),
            crate::memory::FULL_GRAPH_BYTE_BUDGET / (1024 * 1024),
            truncation_reasons.join(", ")
        ),
    );
    error.details = Some(json!({
        "preservedGeneration": preserved_generation, "trigger": "incomplete scan",
        "estimatedRows": rows, "truncationReasons": truncation_reasons,
        "estimatedBytes": crate::memory::estimated_graph_bytes(rows),
        "byteBudget": crate::memory::FULL_GRAPH_BYTE_BUDGET,
    }));
    Err(error)
}

/// Fill `generation_leaf` from the `files` table, the identity snapshot and changes callers read.
fn rebuild_leaf_ledger(
    connection: &rightkit_db::rusqlite::Connection,
) -> Result<(), BlueprintError> {
    let mut statement = connection
        .prepare(
            "SELECT path, content_hash FROM files WHERE content_hash IS NOT NULL ORDER BY path",
        )
        .map_err(|error| BlueprintError::new("blueprint_build_failed", error.to_string()))?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| BlueprintError::new("blueprint_build_failed", error.to_string()))?;
    let mut leaf_files = Vec::new();
    for row in rows {
        let (path, content_hash) =
            row.map_err(|error| BlueprintError::new("blueprint_build_failed", error.to_string()))?;
        leaf_files.push(crate::merkle_ledger::LedgerFile {
            path,
            content_digest: content_hash,
        });
    }
    drop(statement);
    crate::merkle_ledger::compute_full_ledger(connection, &leaf_files)
        .map_err(|error| BlueprintError::new("blueprint_build_failed", error.to_string()))?;
    Ok(())
}

const BATCHED_BUILD_SEED_DIGEST: &str = "batched-build-in-progress";

/// The status digest of the observation a whole-graph build stages until its observed seal
/// replaces it in the commit that publishes the generation.
const WHOLE_GRAPH_PENDING_DIGEST: &str = "whole-graph-build-pending";

/// Files a tree needs before its build is applied in bounded batches instead of one whole graph.
const BATCHED_BUILD_MIN_FILES: usize = 4_000;

/// Build a large tree without materialising its graph (#635). The tree is scanned by digest only, an
/// empty generation is sealed that no reader can mistake for current, and every file is applied as
/// a bounded batch of one staged refresh that publishes with a single commit. `None` when the tree
/// is small and its graph fits the full-build budget, or its scan is incomplete and fits it, and
/// the whole-graph build applies. A build that fails puts back the store it set aside.
fn batched_full_build(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    verified_reason: VerifiedConstructionReason,
    trace: &ConstructionTrace,
) -> Result<Option<Value>, BlueprintError> {
    let scan = graph::scan_repository_digests_with_cancellation(
        root,
        &graph::ScanOptions::default(),
        &context.cancellation,
    )
    .map_err(|error| match error {
        graph::GraphError::Cancelled if context.cancellation.deadline_expired() => {
            BlueprintError::deadline()
        }
        graph::GraphError::Cancelled => BlueprintError::cancelled(),
        error => BlueprintError::new("blueprint_build_failed", error.to_string()),
    })?;
    let estimated_rows = (scan.files.len() as u64)
        .saturating_mul(NEW_FILE_ROW_ESTIMATE)
        .max(countable_rows(db_path).unwrap_or(0));
    if scan.traversal_truncated || scan.file_limit_reached {
        defer_oversized_rebuild(
            estimated_rows,
            !matches!(verified_reason, VerifiedConstructionReason::GraphMissing)
                && db_path.is_file(),
            &scan.truncation_reasons,
        )?;
        return Ok(None);
    }
    if scan.files.is_empty()
        || (scan.files.len() < BATCHED_BUILD_MIN_FILES
            && crate::memory::full_graph_fits(estimated_rows))
    {
        return Ok(None);
    }
    context.check()?;
    let carried_snapshots = if matches!(
        verified_reason,
        VerifiedConstructionReason::IncompatibleGeneration
            | VerifiedConstructionReason::NewerSchema
    ) && db_path.exists()
    {
        store::read_named_snapshots(db_path)
    } else {
        Vec::new()
    };
    trace.stage("quarantine");
    let quarantined_to = quarantine_unusable_store(db_path, verified_reason)?;
    trace.quarantined(quarantined_to.as_deref());
    trace.stage("batched-apply");
    let graph::ScanReport {
        files, scope_skips, ..
    } = scan;
    let state = match apply_seeded_build(
        request,
        context,
        root,
        db_path,
        files,
        &carried_snapshots,
        trace,
    ) {
        Ok(state) => state,
        Err(error) => {
            if let Some(quarantined) = quarantined_to.as_deref() {
                restore_quarantined_store(quarantined, db_path)?;
            }
            return Err(error);
        }
    };
    trace.stage("publish");
    let status = post_apply_status(db_path)?;
    store::write_scope_skips(db_path, &status.generation_id, &scope_skips).map_err(store_error)?;
    {
        let connection = open_store(db_path)?;
        rebuild_leaf_ledger(&connection)?;
    }
    crate::memory::release_unused_memory();
    let summary = BuildSummary {
        state,
        source_hash: status.source_hash,
        complete: status.complete,
        truncation_reasons: status.truncation_reasons,
        nodes: status.nodes,
        edges: status.edges,
        files: status.files,
        observation: status.source_observation,
    };
    finish_build(
        request,
        context,
        root,
        db_path,
        verified_reason,
        BuiltGeneration {
            generation_id: &status.generation_id,
            quarantined_to: quarantined_to.as_deref(),
            summary,
        },
        trace,
    )
    .map(|mut value| {
        if let Some(object) = value.as_object_mut() {
            object.insert("buildMode".into(), json!("batched"));
        }
        Some(value)
    })
}

/// Seal an empty, incomplete generation whose observation matches no repository state, holding the
/// named snapshots carried from a replaced store, then apply every file as bounded batches whose
/// single commit seals it complete. Returns the answer's state: `fresh`, or `stale` while repairs
/// are pending.
fn apply_seeded_build(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    files: Vec<graph::FileRecord>,
    carried_snapshots: &[store::NamedSnapshotRow],
    trace: &ConstructionTrace,
) -> Result<&'static str, BlueprintError> {
    let seed = GraphGeneration {
        schema_version: graph::GRAPH_SCHEMA_VERSION,
        provider: "native-rust".into(),
        provider_version: graph::PROVIDER_VERSION.into(),
        generation_id: format!("xxh128:batched-build-seed-{}", now_unix_ms()),
        source_hash: crate::refresh_view::SourceAggregate::empty().hash(),
        repo_root: root.to_string_lossy().into_owned(),
        complete: false,
        nodes: Vec::new(),
        edges: Vec::new(),
        files: Vec::new(),
        truncation_reasons: Vec::new(),
        scope_skips: Default::default(),
    };
    {
        let mut connection = open_store(db_path)?;
        let observation = json!({
            "sourceClock": Value::Null, "eventKind": Value::Null, "paths": [],
            "head": Value::Null, "dirty": true, "statusDigest": BATCHED_BUILD_SEED_DIGEST,
            "sealedAtUnixMs": now_unix_ms(),
        });
        store::save_generation_with(
            &mut connection,
            &to_store_generation(
                &seed,
                observation,
                &crate::refresh_view::SourceAggregate::empty(),
            ),
            |transaction| store::restore_named_snapshots(transaction, carried_snapshots),
        )
        .map_err(store_error)?;
    }
    context.check()?;
    let changed: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
    let _refresh = crate::memory::refresh_guard();
    let _budget = BatchedBuildBudget::set();
    let attempt = crate::refresh_progress::Attempt::begin(root, request);
    let outcome = run_batches(
        request,
        context,
        root,
        db_path,
        RefreshDelta {
            files,
            changed,
            repair: HashSet::new(),
        },
        RefreshRun {
            trace,
            attempt: &attempt,
        },
    );
    let response = attempt.finish(outcome)?;
    Ok(
        if response.get("state").and_then(Value::as_str) == Some("fresh") {
            "fresh"
        } else {
            "stale"
        },
    )
}

/// Put the store a failed batched build set aside back in place of the build's seed, sidecars
/// included, so its named snapshots stay on disk and the next request rebuilds from it. Without a
/// set-aside store the seed stays: it reads as missing and is built again.
fn restore_quarantined_store(quarantined: &Path, db_path: &Path) -> Result<(), BlueprintError> {
    let sidecar = |path: &Path, suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let failed = |error: std::io::Error| {
        BlueprintError::new("blueprint_store_restore_failed", error.to_string())
    };
    for suffix in ["-wal", "-shm", "-journal"] {
        if let Err(error) = fs::remove_file(sidecar(db_path, suffix)) {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(failed(error));
            }
        }
    }
    fs::rename(quarantined, db_path).map_err(failed)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let from = sidecar(quarantined, suffix);
        if from.exists() {
            fs::rename(&from, sidecar(db_path, suffix)).map_err(failed)?;
        }
    }
    Ok(())
}

fn build_and_publish(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    context.check()?;
    let trace = ConstructionTrace::begin();
    trace.hold_build_lease(root, request, context)?;
    context.check()?;
    let verified_reason = match verified_construction_reason(db_path)? {
        Some(verified) => verified,
        None => {
            // No construction runs: the lease is released so the refresh does not see its own
            // holder as a build in progress.
            drop(trace);
            return match unchanged_generation_response(request, root, db_path)? {
                Some(unchanged) => Ok(unchanged),
                None => incremental_refresh_with_repair(request, context, root, db_path),
            };
        }
    };
    record_construction_event(
        root,
        request,
        verified_reason,
        db_path,
        &trace,
        ConstructionEvent {
            phase: "started",
            generation: None,
            quarantined_to: None,
            error: None,
        },
    )?;
    let outcome = construct_and_publish(request, context, root, db_path, verified_reason, &trace);
    if let Err(error) = &outcome {
        let _ = record_construction_event(
            root,
            request,
            verified_reason,
            db_path,
            &trace,
            ConstructionEvent {
                phase: "failed",
                generation: None,
                quarantined_to: trace.quarantined_to.borrow().as_deref(),
                error: Some(error),
            },
        );
    }
    outcome
}

fn construct_and_publish(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    verified_reason: VerifiedConstructionReason,
    trace: &ConstructionTrace,
) -> Result<Value, BlueprintError> {
    if let Some(built) =
        batched_full_build(request, context, root, db_path, verified_reason, trace)?
    {
        return Ok(built);
    }
    trace.stage("graph");
    // One whole-graph materialisation at a time (#635). Taken after any refresh guard, never
    // before one.
    let full_graph = crate::memory::try_full_graph_guard(crate::memory::OVER_BUDGET_COPY_WAIT)
        .map_err(generation_busy_error)?;
    // Keep graph construction synchronous so no detached worker can outlive
    // this call; its checkpoints observe request cancellation & deadline.
    // The scan is taken here (as `build_generation_with_cancellation` does) so the sealed source
    // identity is the aggregate a refresh updates by delta, from the files this build read.
    let options = GraphOptions::default();
    let built = fs::canonicalize(root)
        .map_err(|error| graph::GraphError::Root(error.to_string()))
        .and_then(|canonical| {
            let scan = graph::scan_repository_with_cancellation(
                &canonical,
                &options.scan,
                &context.cancellation,
            )?;
            let aggregate = crate::refresh_view::SourceAggregate::from_files(&scan.files);
            graph::build_generation_from_files_with_cancellation(
                &canonical,
                scan,
                &options,
                &context.cancellation,
            )
            .map(|graph| (graph, aggregate, canonical))
        });
    let (mut graph, source_aggregate, canonical) = match built {
        Ok(built) => built,
        Err(error) => {
            return Err(match error {
                graph::GraphError::Cancelled if context.cancellation.deadline_expired() => {
                    BlueprintError::deadline()
                }
                graph::GraphError::Cancelled => BlueprintError::cancelled(),
                error => BlueprintError::new("blueprint_build_failed", error.to_string()),
            });
        }
    };
    graph.source_hash = source_aggregate.hash();
    trace.stage("store");
    context.check()?;
    let generation_id = graph.generation_id.clone();
    // Gap 3 (lane STORE2): persist head/dirty with the generation at build
    // time, matching legacy `identityFromStore`'s `envelope.sourceObservation`
    // (`{ head, dirty }`), rather than leaving snapshot/changes callers to
    // recompute git state live at query time.
    //
    // Lane WIRE2 (NCL-02, git-source-observation.mjs row): this used to call
    // `lib_application_snapshots::current_git_identity`, a second,
    // independently drifted git observer (different porcelain exclusion set,
    // no statusDigest) -- exactly the split the legacy module's header
    // comment warns against. Build time and freshness-receipt time must run
    // the identical observer, so this calls the canonical
    // `git_source_observation` port directly and also persists its
    // `statusDigest`, the bounded worktree fingerprint freshness comparisons
    // are built on.
    //
    // The observation is taken after the whole-graph guard and the whole graph build, so a HEAD,
    // index or worktree change that landed while this build queued is seen by it. It runs in a
    // scoped worker beside the store work, so its git subprocess pair is not waited for in series;
    // the worker is joined only after the graph, its stored copy, the aggregate and the guard are
    // released, and the scope joins it on every path out, so none outlives this call. The worker
    // starts after the graph was read, so a source change made while it was read is not covered by
    // the observation: the tree is digest-scanned again after the join and a different source hash
    // refuses the seal. Any error before the commit puts a set-aside store back.
    let root_text = root.to_string_lossy().into_owned();
    let observation_for = |git: Option<&crate::git_source_observation::GitSourceObservation>| {
        json!({
            "sourceClock": request.input.get("sourceClock").cloned().unwrap_or(Value::Null),
            "eventKind": request.input.get("eventKind").cloned().unwrap_or(Value::Null),
            "paths": request.input.get("paths").cloned().unwrap_or_else(|| json!([])),
            "head": git.map(|observation| observation.head.clone()),
            "dirty": git.map(|observation| observation.dirty),
            "statusDigest": git.map(|observation| observation.status_digest.clone()),
            "sealedAtUnixMs": now_unix_ms(),
        })
    };
    let (summary, quarantined_to) = std::thread::scope(
        |scope| -> Result<(BuildSummary, Option<PathBuf>), BlueprintError> {
            // A worker that cannot be launched is not an error: the same observation is taken in
            // line at the join point, after the guard is released.
            // A panic is caught at the worker boundary and reported through the join, so an early
            // return that never joins the worker cannot make the scope itself panic.
            let observer = std::thread::Builder::new()
                .name("blueprint-git-observation".into())
                .spawn_scoped(scope, || {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        crate::git_source_observation::git_source_observation(&root_text)
                    }))
                    .map_err(|_| ())
                })
                .ok();
            // Named snapshots are records, not derived rows: they are read before the old store is
            // set aside and written back into the new one (01.1).
            let carried_snapshots = if matches!(
                verified_reason,
                VerifiedConstructionReason::IncompatibleGeneration
                    | VerifiedConstructionReason::NewerSchema
            ) && db_path.exists()
            {
                store::read_named_snapshots(db_path)
            } else {
                Vec::new()
            };
            let quarantined_to = quarantine_unusable_store(db_path, verified_reason)?;
            trace.quarantined(quarantined_to.as_deref());
            // Everything from here to the commit runs in one closure that owns the connection and
            // the transaction, so both are dropped when it returns, error or not, before a
            // set-aside store is put back over the file they held.
            let staged = (|| -> Result<BuildSummary, BlueprintError> {
                let mut connection = open_store(db_path)?;
                // Nothing between the graph build and the store write observed
                // cancellation; a shutdown firing during the SQLite write otherwise
                // stays invisible until the next checkpoint.
                context.check()?;
                // The whole generation is staged in this one transaction with a placeholder
                // observation no row, summary or reader depends on, and nothing is published
                // until the commit below carries the observed seal with it.
                let pending = json!({
                    "sourceClock": Value::Null, "eventKind": Value::Null, "paths": [],
                    "head": Value::Null, "dirty": true, "statusDigest": WHOLE_GRAPH_PENDING_DIGEST,
                    "sealedAtUnixMs": now_unix_ms(),
                });
                let transaction = connection
                    .transaction()
                    .map_err(|error| store_error(error.into()))?;
                let stored = to_store_generation(&graph, pending, &source_aggregate);
                store::save_generation_in(&transaction, &stored, |transaction| {
                    write_surface_and_refs(transaction, root, &graph, context)
                })
                .map_err(store_error)?;
                drop(stored);
                store::restore_named_snapshots(&transaction, &carried_snapshots)
                    .map_err(store_error)?;
                store::write_scope_skips_on(&transaction, &generation_id, &graph.scope_skips)
                    .map_err(store_error)?;
                // Gap 2 (lane STORE2): populate `generation_leaf` from the just-written
                // `files` table so snapshot/changes leaf identity comes from the same
                // table legacy's `identityFromStore` reads (`generation_leaf WHERE
                // kind='file'`), instead of native callers reading `files` directly.
                rebuild_leaf_ledger(&transaction)?;
                // The legacy build publishes generated human docs after its graph/store
                // commit. Native builds have the same side effect through the Rust port;
                // `lib_generated_docs` reads the just-published generation directly when
                // retired JSON projection files are absent. A docs conflict is a typed
                // successful result with fallback output, matching the legacy contract.
                let mut summary = BuildSummary {
                    state: "fresh",
                    source_hash: graph.source_hash.clone(),
                    complete: graph.complete,
                    truncation_reasons: json!(graph.truncation_reasons),
                    nodes: graph.nodes.len() as u64,
                    edges: graph.edges.len() as u64,
                    files: graph.files.len() as u64,
                    observation: Value::Null,
                };
                // The rows are staged: nothing below reads the graph, so free it and let the next
                // queued build start before this one joins its observation and commits.
                drop((graph, source_aggregate));
                drop(full_graph);
                let git_identity = match observer {
                    Some(worker) => {
                        let panicked = || {
                            BlueprintError::new(
                                "blueprint_build_failed",
                                "git source observation worker panicked",
                            )
                        };
                        worker
                            .join()
                            .map_err(|_| panicked())?
                            .map_err(|_| panicked())?
                    }
                    None => crate::git_source_observation::git_source_observation(&root_text),
                };
                // The observation was taken after the graph was read, so it cannot vouch for a
                // source change made while the graph was read. The tree is digest-scanned again
                // with the build's root and options, now that the observation is in hand, and a
                // different source hash refuses the seal: the status it would carry describes a
                // tree the staged graph is not of. Truncation is the build's own, as the same
                // options bound both scans.
                let rescanned = graph::scan_repository_digests_with_cancellation(
                    &canonical,
                    &options.scan,
                    &context.cancellation,
                )
                .map_err(|error| match error {
                    graph::GraphError::Cancelled if context.cancellation.deadline_expired() => {
                        BlueprintError::deadline()
                    }
                    graph::GraphError::Cancelled => BlueprintError::cancelled(),
                    error => BlueprintError::new("blueprint_build_failed", error.to_string()),
                })?;
                let observed_hash =
                    crate::refresh_view::SourceAggregate::from_files(&rescanned.files).hash();
                drop(rescanned);
                if observed_hash != summary.source_hash {
                    return Err(source_changed_during_build(
                        &summary.source_hash,
                        &observed_hash,
                    ));
                }
                context.check()?;
                let observation = observation_for(git_identity.as_ref());
                store::replace_source_observation(&transaction, &observation)
                    .map_err(store_error)?;
                context.check()?;
                // The last step that can fail: a commit that returns an error published nothing,
                // and nothing after it returns one, so a restore never meets committed data.
                transaction
                    .commit()
                    .map_err(|error| store_error(error.into()))?;
                drop(connection);
                summary.observation = observation;
                Ok(summary)
            })();
            match staged {
                Ok(summary) => Ok((summary, quarantined_to)),
                Err(error) => {
                    // The connection and transaction are gone, so the set-aside store goes back
                    // as it does after a failed batched build; the named snapshots it holds
                    // stay on disk and the next request rebuilds from it.
                    if let Some(quarantined) = quarantined_to.as_deref() {
                        restore_quarantined_store(quarantined, db_path).map_err(
                            |mut restore| {
                                restore.details = Some(json!({
                                    "failedBuild": {"code": &error.code, "message": &error.message},
                                }));
                                restore
                            },
                        )?;
                        trace.quarantined(None);
                    }
                    Err(error)
                }
            }
        },
    )?;
    trace.stage("publish");
    finish_build(
        request,
        context,
        root,
        db_path,
        verified_reason,
        BuiltGeneration {
            generation_id: &generation_id,
            quarantined_to: quarantined_to.as_deref(),
            summary,
        },
        trace,
    )
}

/// A build whose tree changed while its graph was read: its staged rows are of a tree that is no
/// longer there, so nothing is sealed and the build can be asked for again.
fn source_changed_during_build(expected: &str, observed: &str) -> BlueprintError {
    let mut error = BlueprintError::new(
        "blueprint_source_changed",
        "repository source changed while the generation was built; retry the build",
    );
    error.retryable = true;
    error.details = Some(json!({"expectedSourceHash": expected, "observedSourceHash": observed}));
    error
}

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

fn finish_build(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
    verified_reason: VerifiedConstructionReason,
    built: BuiltGeneration<'_>,
    trace: &ConstructionTrace,
) -> Result<Value, BlueprintError> {
    let BuiltGeneration {
        generation_id,
        quarantined_to,
        summary,
    } = built;
    record_construction_event(
        root,
        request,
        verified_reason,
        db_path,
        trace,
        ConstructionEvent {
            phase: "succeeded",
            generation: Some(generation_id),
            quarantined_to,
            error: None,
        },
    )?;
    if let Some(graph) = db_path.parent() {
        crate::graph_dir::record_volume(root, graph);
        crate::graph_dir::remove_replaced_stores(graph, &mut Default::default());
    }
    context.check()?;
    // Generated human docs (`docs/` + README pointer) mutate the user's working
    // tree, so they are opt-in (`generateDocs: true`); a default build only
    // writes Blueprint's own store under `.agent/`.
    let generate_docs_requested = request
        .input
        .get("generateDocs")
        .or_else(|| request.input.get("generate-docs"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if generate_docs_requested {
        // The product doc is written from the stored claims, so they are projected first. A
        // projection that fails is reported by the answer's `documentProjection` below.
        let _ = ensure_document_projection(root, db_path, context);
    }
    let docs_value = if generate_docs_requested {
        let docs_options = crate::lib_generated_docs::GenerateDocsOptions {
            no_readme_link: request
                .input
                .get("noReadmeLink")
                .or_else(|| request.input.get("no-readme-link"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            dry_run: request
                .input
                .get("docsDryRun")
                .or_else(|| request.input.get("docs-dry-run"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        };
        // Docs generation is a bounded but uncancellable phase; at least refuse
        // to enter it once shutdown has been requested.
        context.check()?;
        let docs_result = crate::lib_generated_docs::generate_docs(root, docs_options)
            .map_err(|error| BlueprintError::new("blueprint_docs_failed", error.to_string()))?;
        json!({
            "mode": docs_result.mode,
            "conflicts": docs_result.conflicts,
            "wrote": docs_result.wrote,
            "fallback": docs_result.fallback,
            "readme": docs_result.readme.map(|mode| json!({"mode": match mode {
                crate::lib_generated_docs::ReadmePointerMode::Absent => "absent",
                crate::lib_generated_docs::ReadmePointerMode::Created => "created",
                crate::lib_generated_docs::ReadmePointerMode::Updated => "updated",
            }})),
            "retired": docs_result.retired,
            "plan": docs_result.plan.iter().map(|file| json!({
                "path": file.path,
                "action": match file.action {
                    crate::lib_generated_docs::DocAction::Created => "created",
                    crate::lib_generated_docs::DocAction::Changed => "changed",
                    crate::lib_generated_docs::DocAction::Unchanged => "unchanged",
                    crate::lib_generated_docs::DocAction::Removed => "removed",
                },
            })).collect::<Vec<_>>(),
        })
    } else {
        json!({"mode": "skipped", "conflicts": [], "wrote": [], "fallback": [], "readme": null, "retired": [], "plan": []})
    };
    context.check()?;
    bounded_generation_response(
        request,
        json!({
            "schemaVersion": 1,
            "operation": request.method.as_str(),
            "state": summary.state,
            "generationId": generation_id,
            "repoRoot": root.to_string_lossy(),
            "storePath": db_path.to_string_lossy(),
            "sourceHash": summary.source_hash,
            "complete": summary.complete,
            "truncationReasons": summary.truncation_reasons,
            "counts": {"nodes": summary.nodes, "edges": summary.edges, "files": summary.files},
            "sourceClock": request.input.get("sourceClock").cloned().unwrap_or(Value::Null),
            "eventKind": request.input.get("eventKind").cloned().unwrap_or(Value::Null),
            "sourceObservation": summary.observation,
            "docsResult": docs_value,
        }),
    )
}

/// Fill `files.surface_hash` and `files.surface_symbols` (02.1) and the raw reference rows (`refs`, 02.6) for every code file
/// of a complete build, inside the transaction that publishes the graph. Each file is read once
/// and only when its bytes still match the digest the graph was built from, so a file edited since
/// the scan keeps a NULL hash (a changed surface) and no rows. Memory holds one file's nodes at a
/// time. A cancelled request stops early; what is missing reads as a changed surface.
fn write_surface_and_refs(
    connection: &rightkit_db::rusqlite::Connection,
    root: &Path,
    graph: &GraphGeneration,
    context: &RequestContext,
) -> Result<(), StoreError> {
    let mut node_indexes: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut digests: HashMap<&str, &str> = HashMap::new();
    for (index, node) in graph.nodes.iter().enumerate() {
        let Some(path) = node.path.as_deref() else {
            continue;
        };
        if node.kind == "file" {
            if let Some(digest) = node
                .evidence
                .first()
                .and_then(|evidence| evidence.get("contentHash"))
                .and_then(Value::as_str)
            {
                digests.insert(path, digest);
            }
        } else {
            node_indexes.entry(path).or_default().push(index);
        }
    }
    let mut resolved_names: HashMap<&str, std::collections::BTreeSet<String>> = HashMap::new();
    for edge in graph
        .edges
        .iter()
        .filter(|edge| edge.kind == "CALLS" && edge.target.is_some())
    {
        let first = edge.evidence.first();
        if let (Some(path), Some(name)) = (
            first
                .and_then(|evidence| evidence.get("path"))
                .and_then(Value::as_str),
            first
                .and_then(|evidence| evidence.get("callName"))
                .and_then(Value::as_str),
        ) {
            resolved_names
                .entry(path)
                .or_default()
                .insert(name.to_owned());
        }
    }
    let mut paths: Vec<&str> = digests
        .keys()
        .copied()
        .filter(|path| graph::is_code_path(path))
        .collect();
    paths.sort_unstable();
    for path in paths {
        if context.cancellation.is_cancelled() {
            break;
        }
        let absolute = root.join(path);
        let too_large = fs::metadata(&absolute)
            .map(|metadata| metadata.len() > MAX_SOURCE_FILE_BYTES)
            .unwrap_or(true);
        if too_large {
            continue;
        }
        let Ok(bytes) = fs::read(&absolute) else {
            continue;
        };
        if normalize_digest(&crate::identity::content_digest(&bytes))
            != normalize_digest(digests[path])
        {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let nodes: Vec<crate::model::GraphNode> = node_indexes
            .get(path)
            .map(|indexes| {
                indexes
                    .iter()
                    .map(|index| graph.nodes[*index].clone())
                    .collect()
            })
            .unwrap_or_default();
        let snapshot = crate::surface_hash::compute(path, &nodes, Some(text.as_ref()));
        connection.execute(
            "UPDATE files SET surface_hash = ?1, surface_symbols = ?2 WHERE path = ?3",
            rightkit_db::rusqlite::params![snapshot.hash, snapshot.stored_symbols(), path],
        )?;
        crate::ref_rows::apply_ref_update(
            connection,
            path,
            &crate::ref_rows::RefUpdate {
                rows: crate::ref_rows::extract_refs(path, &text),
                resolved_names: resolved_names.get(path).cloned().unwrap_or_default(),
            },
        )?;
    }
    Ok(())
}

/// Sets an unusable store aside as `<db>.corrupt-<unix-ms>` (unreadable store) or
/// `<db>.replaced-<unix-ms>` (newer or incompatible schema, which is never labelled corrupt,
/// MDP-011/MDP-047) (main file and sidecars; nothing is deleted here) and returns where it went.
/// Either is deleted once a later build has published (`finish_build`) unless it cannot be read or
/// holds a named snapshot the new store lacks. The caller's request id and the verified
/// reason are recorded in `full-constructions.jsonl`.
fn quarantine_unusable_store(
    db_path: &Path,
    reason: VerifiedConstructionReason,
) -> Result<Option<PathBuf>, BlueprintError> {
    if !matches!(
        reason,
        VerifiedConstructionReason::UnrecoverableCorruption
            | VerifiedConstructionReason::NewerSchema
            | VerifiedConstructionReason::IncompatibleGeneration
    ) || !db_path.exists()
    {
        return Ok(None);
    }
    let options = match reason {
        VerifiedConstructionReason::UnrecoverableCorruption => {
            rightkit_db::QuarantineOptions::default()
        }
        _ => rightkit_db::QuarantineOptions {
            name: rightkit_db::QuarantineStamp::Custom(|at| {
                let millis = at
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_millis())
                    .unwrap_or_default();
                format!(".replaced-{millis}")
            }),
            ..rightkit_db::QuarantineOptions::default()
        },
    };
    rightkit_db::quarantine_database_opts(db_path, &options)
        .map(Some)
        .map_err(|error| {
            BlueprintError::new("blueprint_store_quarantine_failed", error.to_string())
        })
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

fn construction_lease_options() -> rightkit_fs::LeaseOptions {
    rightkit_fs::LeaseOptions::new(BUILD_LEASE_TTL).label("repo-graph construction")
}

fn construction_in_progress(holder: &rightkit_fs::LeaseInfo) -> BlueprintError {
    let mut error = BlueprintError::new(
        "blueprint_construction_in_progress",
        format!(
            "process {} is already building this repository's graph",
            holder.pid
        ),
    );
    error.details = Some(json!({"holderPid": holder.pid}));
    error
}

fn lease_failed(error: impl std::fmt::Display) -> BlueprintError {
    BlueprintError::new("blueprint_construction_lease_failed", error.to_string())
}

/// The live holder of the build lease beside the store at `db_path`, while a build runs.
fn live_construction_holder(
    db_path: &Path,
) -> Result<Option<rightkit_fs::LeaseInfo>, BlueprintError> {
    rightkit_fs::Lease::peek(&db_path.with_file_name(CONSTRUCTION_LEASE_FILE))
        .map(|record| {
            record.filter(|holder| {
                holder.label != crate::graph_dir::PRUNE_LEASE_LABEL
                    && !holder.staleness().is_stale()
            })
        })
        .map_err(lease_failed)
}

/// Whether a request of this method reads the stored generation, so that an absent or unreadable
/// store may be a build that has not yet published its seed.
fn reads_stored_generation(method: Operation) -> bool {
    matches!(
        method,
        Operation::Embed
            | Operation::FindingsGet
            | Operation::FindingsExplain
            | Operation::FindingsEvidencePack
            | Operation::FindingsBaselineCapture
            | Operation::FindingsBaselineList
            | Operation::FindingsSarif
            | Operation::DocumentTruth
            | Operation::SnapshotGet
            | Operation::SnapshotList
            | Operation::Changes
            | Operation::Search
            | Operation::Resolve
            | Operation::Recall
            | Operation::Expand
            | Operation::Impact
            | Operation::Path
            | Operation::Architecture
            | Operation::Neighborhood
            | Operation::Traverse
            | Operation::FreshnessObserve
            | Operation::FreshnessBarrier
            | Operation::FreshnessReconcile
            | Operation::FreshnessOverlay
            | Operation::Export
    )
}

/// Whether the store at `db_path` holds a committed generation whose envelope can be read: the
/// same test `status` applies before it reports a generation. A store that is absent, has no
/// schema, has no envelope row, or holds a partly written envelope is not readable.
fn committed_generation_readable(db_path: &Path) -> bool {
    db_path.exists()
        && store::open_store_read_only(db_path)
            .ok()
            .and_then(|connection| store::read_generation_envelope(&connection).ok().flatten())
            .is_some_and(|envelope| graph_metadata_from_envelope(envelope).is_ok())
}

/// A read that failed for want of a readable generation, while a live holder owns the construction
/// lease, is answered as that build in flight (`blueprint_construction_in_progress`), as `status`
/// answers `building`. Every other failure is returned unchanged: a readable committed generation
/// (an earlier one included) keeps its own answer, and with no live holder, or a lease that cannot
/// be read, the missing or corrupt refusal stands. Nothing is written.
fn report_build_in_flight(db_path: &Path, error: BlueprintError) -> BlueprintError {
    if error.code != "blueprint_store_missing" && error.code != "blueprint_store_corrupt" {
        return error;
    }
    if committed_generation_readable(db_path) {
        return error;
    }
    match live_construction_holder(db_path) {
        Ok(Some(holder)) => construction_in_progress(&holder),
        _ => error,
    }
}

/// Whether a sealed source observation is the one a batched build seals on its empty seed, before
/// the single commit that publishes the build.
fn is_build_seed(observation: Option<&Value>) -> bool {
    observation
        .and_then(|observation| observation.get("statusDigest"))
        .and_then(Value::as_str)
        == Some(BATCHED_BUILD_SEED_DIGEST)
}

/// No reader answers from a batched build's seed: `blueprint_construction_in_progress` while its
/// builder holds the lease, `blueprint_store_missing` once it is gone, as before any build.
pub(crate) fn refuse_build_seed(
    db_path: &Path,
    observation: Option<&Value>,
) -> Result<(), BlueprintError> {
    if !is_build_seed(observation) {
        return Ok(());
    }
    Err(match live_construction_holder(db_path)? {
        Some(holder) => construction_in_progress(&holder),
        None => BlueprintError::new(
            "blueprint_store_missing",
            "the last build of this repository's graph did not finish; a refresh builds it again",
        ),
    })
}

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
fn construction_receipts_path(root: &Path) -> PathBuf {
    crate::graph_dir::graph_dir(root).join("full-constructions.jsonl")
}

fn append_construction_row(path: &Path, record: &Value) -> Result<(), BlueprintError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            BlueprintError::new("blueprint_construction_receipt_failed", error.to_string())
        })?;
    }
    let mut line = record.to_string().into_bytes();
    line.push(b'\n');
    rightkit_fs::append_record(
        path,
        &line,
        rightkit_fs::AppendOptions::default().durable(false),
    )
    .map(|_| ())
    .map_err(|error| {
        BlueprintError::new("blueprint_construction_receipt_failed", error.to_string())
    })
}

/// Marks every construction that began in a process that is gone and never wrote a terminal row as
/// `abandoned`, so a killed build leaves a reason on disk. Its stage and elapsed time are the last
/// `progress` row the dead process wrote and the span up to it, not the time of this sweep. A row from this process or from a live
/// one is left alone: its build may still be running. It runs once per repository for each
/// process, on that process's first request for it that finds the build lease free, and holds the
/// lease while it reads and writes the file, so no other sweep or construction appends meanwhile.
/// It keeps the rows of the last `CONSTRUCTION_RECEIPTS_KEPT` constructions, rewriting the file
/// through a temporary file and a rename when there are more.
fn record_abandoned_constructions(root: &Path) {
    static SWEPT: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    let swept = SWEPT.get_or_init(Mutex::default);
    if swept
        .lock()
        .map(|swept| swept.contains(root))
        .unwrap_or(true)
    {
        return;
    }
    let path = construction_receipts_path(root);
    if !path.is_file() {
        if let Ok(mut swept) = swept.lock() {
            swept.insert(root.to_path_buf());
        }
        return;
    }
    let lease = crate::graph_dir::graph_dir(root).join(CONSTRUCTION_LEASE_FILE);
    let Ok(rightkit_fs::Acquire::Acquired(_held)) =
        rightkit_fs::Lease::try_acquire(&lease, &construction_lease_options())
    else {
        return;
    };
    if let Ok(mut swept) = swept.lock() {
        swept.insert(root.to_path_buf());
    }
    let Ok(text) = fs::read_to_string(&path) else {
        return;
    };
    let mut rows: Vec<Value> = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let finished: HashSet<&str> = rows
        .iter()
        .filter(|row| {
            matches!(
                row.get("phase").and_then(Value::as_str),
                Some("succeeded" | "failed" | "abandoned")
            )
        })
        .filter_map(|row| row.get("constructionId").and_then(Value::as_str))
        .collect();
    let own = std::process::id();
    let mut abandoned = Vec::new();
    for row in &rows {
        if row.get("phase").and_then(Value::as_str) != Some("started") {
            continue;
        }
        let Some(id) = row.get("constructionId").and_then(Value::as_str) else {
            continue;
        };
        let Some(pid) = row
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
        else {
            continue;
        };
        if finished.contains(id) || pid == own || rightkit_fs::process_alive(pid) {
            continue;
        }
        let began = row.get("startedAtUnixMs").and_then(Value::as_u64);
        let last_seen = rows.iter().rfind(|seen| {
            seen.get("phase").and_then(Value::as_str) == Some("progress")
                && seen.get("constructionId").and_then(Value::as_str) == Some(id)
        });
        let stage = last_seen
            .and_then(|seen| seen.get("stage").cloned())
            .unwrap_or_else(|| json!("scan"));
        let last_seen_ms = last_seen
            .and_then(|seen| seen.get("atUnixMs").and_then(Value::as_u64))
            .or(began);
        let record = json!({
            "schemaVersion":1,"phase":"abandoned","constructionId":id,"pid":pid,
            "caller":row.get("caller").cloned().unwrap_or(Value::Null),
            "verifiedReason":row.get("verifiedReason").cloned().unwrap_or(Value::Null),
            "evidence":row.get("evidence").cloned().unwrap_or(Value::Null),
            "resultingGeneration":Value::Null,
            "stage":stage,
            "error":{"code":"construction_abandoned","message":"the process that began this construction ended before it wrote a result"},
            "elapsedMs":began.zip(last_seen_ms).map(|(began, seen)| seen.saturating_sub(began)),
            "lastSeenUnixMs":last_seen_ms,
            "observedAtUnixMs":now_unix_ms(),
            "startedAtUnixMs":began,
        });
        let _ = append_construction_row(&path, &record);
        abandoned.push(record);
    }
    rows.extend(abandoned);
    let mut seen = HashSet::new();
    let constructions: Vec<&str> = rows
        .iter()
        .filter_map(|row| row.get("constructionId").and_then(Value::as_str))
        .filter(|id| seen.insert(*id))
        .collect();
    if constructions.len() <= CONSTRUCTION_RECEIPTS_KEPT {
        return;
    }
    let kept: HashSet<&str> = constructions[constructions.len() - CONSTRUCTION_RECEIPTS_KEPT..]
        .iter()
        .copied()
        .collect();
    let mut text = String::new();
    for row in rows.iter().filter(|row| {
        row.get("constructionId")
            .and_then(Value::as_str)
            .is_some_and(|id| kept.contains(id))
    }) {
        text.push_str(&row.to_string());
        text.push('\n');
    }
    let _ = rightkit_fs::atomic_write_private(&path, text.as_bytes());
}

/// Constructions whose rows `full-constructions.jsonl` keeps.
const CONSTRUCTION_RECEIPTS_KEPT: usize = 100;

struct ConstructionEvent<'a> {
    phase: &'a str,
    generation: Option<&'a str>,
    quarantined_to: Option<&'a Path>,
    error: Option<&'a BlueprintError>,
}

fn record_construction_event(
    root: &Path,
    request: &BlueprintRequest,
    reason: VerifiedConstructionReason,
    db_path: &Path,
    trace: &ConstructionTrace,
    event: ConstructionEvent<'_>,
) -> Result<(), BlueprintError> {
    let ConstructionEvent {
        phase,
        generation,
        quarantined_to,
        error,
    } = event;
    let evidence = match reason {
        VerifiedConstructionReason::GraphMissing => {
            json!({"storePath":db_path,"storeExisted":false})
        }
        VerifiedConstructionReason::UnrecoverableCorruption => {
            json!({"storePath":db_path,"storeExisted":true,"generationReadable":false,"quarantinedTo":quarantined_to})
        }
        VerifiedConstructionReason::IncompatibleGeneration => {
            json!({"storePath":db_path,"storeExisted":true,"incompatibleGeneration":true,"supportedGraphSchema":graph::GRAPH_SCHEMA_VERSION,"quarantinedTo":quarantined_to})
        }
        VerifiedConstructionReason::NewerSchema => {
            json!({"storePath":db_path,"storeExisted":true,"newerSchema":true,"supportedSchema":crate::migrations::SCHEMA_VERSION,"quarantinedTo":quarantined_to})
        }
    };
    let receipts = construction_receipts_path(root);
    if phase == "started" {
        *trace.receipts.borrow_mut() = Some(receipts.clone());
    }
    let elapsed_ms = u64::try_from(trace.started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let record = json!({
        "schemaVersion":1,"phase":phase,"constructionId":trace.id,"pid":std::process::id(),
        "caller":{"requestId":request.request_id,"operation":request.method.as_str()},
        "verifiedReason":reason.code(),"evidence":evidence,"resultingGeneration":generation,
        "stage":trace.stage.get(),"elapsedMs":elapsed_ms,
        "error":error.map(|error| json!({"code":error.code,"message":error.to_string()})),
        "startedAtUnixMs":now_unix_ms().saturating_sub(elapsed_ms),
    });
    append_construction_row(&receipts, &record)
}

// Detailed omissions remain in the durable generation. Project only as many
// as fit on wire, accounting for the actual response envelope & UTF-8 bytes.
//
// When no receipt listing is left to shrink and the response is still over the byte ceiling,
// it is trimmed the way `query::fit_any_result` trims other operations (largest collections
// halved, each cut recorded as a `byte_ceiling` omission with its count), then the remaining
// free-form receipt fields are cut; the response carries `truncated: true` and `byteCeiling`.
// The answer is never refused for size alone (#601); the limit values are unchanged.
/// A status answer is never refused for its size (#601): when trimming its receipts cannot bring it
/// inside the bound, it is reduced to the fields a caller decides on, marked `truncated`.
fn bounded_status_response(
    request: &BlueprintRequest,
    value: Value,
) -> Result<Value, BlueprintError> {
    const ESSENTIAL: [&str; 14] = [
        "schemaVersion",
        "operation",
        "state",
        "fresh",
        "indexedRevision",
        "currentHead",
        "generationId",
        "sourceHash",
        "repoRoot",
        "storePath",
        "complete",
        "refreshCommand",
        "storeModifiedAtMs",
        "storeAgeSecs",
    ];
    let essentials: serde_json::Map<String, Value> = ESSENTIAL
        .iter()
        .filter_map(|field| {
            value
                .get(*field)
                .map(|node| ((*field).to_owned(), node.clone()))
        })
        .collect();
    match bounded_generation_response(request, value) {
        Err(error) if error.code == "blueprint_oversized" => {
            let mut reduced = Value::Object(essentials);
            reduced["truncated"] = json!(true);
            reduced["omissions"] = json!([{
                "reason": "response_projection",
                "field": "status_receipts",
                "count": 1,
            }]);
            Ok(reduced)
        }
        other => other,
    }
}

fn bounded_generation_response(
    request: &BlueprintRequest,
    mut value: Value,
) -> Result<Value, BlueprintError> {
    let count = value["truncationReasons"].as_array().map_or(0, Vec::len);
    value["truncationReasonCount"] = json!(count);
    value["truncationReasonsOmitted"] = json!(0);
    // Receipt listings are not data channels. A large enrolled repository can invalidate thousands
    // of paths in one refresh, and the freshness receipt of `status` carries every changed path
    // (`freshnessReceipt.staleSources.paths`, #601). Without projection the listing alone overflows
    // the response bound and the answer is refused. Record authoritative counts up front so each
    // listing can shrink without losing the truth.
    const RECEIPT_LISTS: [&str; 4] = [
        "invalidatedPaths",
        "changedPaths",
        "pendingChanges",
        "freshnessReceipt.staleSources.paths",
    ];
    for field in RECEIPT_LISTS {
        if let Some(length) = receipt_list(&value, field).map(Vec::len) {
            set_receipt_counter(&mut value, field, "Count", json!(length));
            set_receipt_counter(&mut value, field, "Omitted", json!(0));
        }
    }
    // `omissions` is keyed by field: each shrink rewrites that field's single
    // entry with its cumulative count. Appending per iteration left several
    // cumulative entries for a re-shrunk field (double-counting on sum), and
    // the truncationReasons branch previously overwrote the array entirely,
    // dropping receipt-field omissions recorded in earlier iterations.
    fn record_omission(value: &mut Value, field: &str, omitted: u64) {
        let mut omissions = value
            .get("omissions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        omissions.retain(|entry| entry.get("field").and_then(Value::as_str) != Some(field));
        if omitted > 0 {
            omissions
                .push(json!({"reason": "response_projection", "field": field, "count": omitted}));
        }
        value["omissions"] = json!(omissions);
    }
    loop {
        let response = crate::api::BlueprintResponse::success(
            request.request_id.clone(),
            request.generation.clone(),
            value.clone(),
        );
        match response.validate(crate::api::Bounds::default()) {
            Ok(()) => return Ok(value),
            Err(error) => {
                if let Some(reasons) = value["truncationReasons"].as_array_mut() {
                    if reasons.pop().is_some() {
                        let omitted = count - reasons.len();
                        value["truncationReasonsOmitted"] = json!(omitted);
                        record_omission(&mut value, "truncationReasons", omitted as u64);
                        continue;
                    }
                }
                // Shrink the largest receipt listing geometrically so the
                // loop re-validates O(log n) times rather than once per path.
                let largest = RECEIPT_LISTS
                    .iter()
                    .filter_map(|field| {
                        receipt_list(&value, field).map(|list| (*field, list.len()))
                    })
                    .filter(|(_, length)| *length > 0)
                    .max_by_key(|(_, length)| *length)
                    .map(|(field, _)| field);
                let Some(field) = largest else {
                    if error.code != "blueprint_oversized" {
                        return Err(error);
                    }
                    return trim_to_byte_ceiling(request, value, error);
                };
                let kept = {
                    let list = receipt_list_mut(&mut value, field)
                        .expect("largest receipt field is an array");
                    list.truncate(list.len() / 2);
                    list.len()
                };
                let total = receipt_counter(&value, field, "Count")
                    .and_then(Value::as_u64)
                    .unwrap_or(kept as u64);
                let omitted = total.saturating_sub(kept as u64);
                set_receipt_counter(&mut value, field, "Omitted", json!(omitted));
                record_omission(&mut value, field, omitted);
            }
        }
    }
}

/// Records `omitted` more cut items for `field` in the response's `omissions` receipt, in the
/// single cumulative `byte_ceiling` entry per field that `query::fit_any_result` keeps.
fn add_byte_ceiling_omission(value: &mut Value, field: &str, omitted: u64) {
    if !value.get("omissions").is_some_and(Value::is_array) {
        value["omissions"] = json!([]);
    }
    let Some(omissions) = value["omissions"].as_array_mut() else {
        return;
    };
    if let Some(existing) = omissions
        .iter_mut()
        .find(|entry| entry["reason"] == "byte_ceiling" && entry["field"] == field)
    {
        existing["count"] = json!(existing["count"].as_u64().unwrap_or(0) + omitted);
    } else {
        omissions.push(json!({"reason": "byte_ceiling", "field": field, "count": omitted}));
    }
}

/// A response that is over the byte ceiling with no receipt listing left to shrink. Marks it
/// truncated, halves its largest collections (`query::fit_to_byte_ceiling`), then cuts the
/// free-form receipt fields (`sourceObservation`, `freshnessReceipt`, `detail`), largest first:
/// a long string is halved, anything else is dropped to `null`. Every cut is recorded in
/// `omissions` (`byte_ceiling`, field, count; a string's count is its removed characters). Only
/// if the response still cannot fit does it return `error`, the size failure that sent it here.
fn trim_to_byte_ceiling(
    request: &BlueprintRequest,
    mut value: Value,
    error: BlueprintError,
) -> Result<Value, BlueprintError> {
    let bounds = crate::api::Bounds::default();
    let fits = |candidate: &Value| {
        crate::api::BlueprintResponse::success(
            request.request_id.clone(),
            request.generation.clone(),
            candidate.clone(),
        )
        .validate(bounds)
        .is_ok()
    };
    value["truncated"] = json!(true);
    value["byteCeiling"] = json!(bounds.max_response_bytes);
    query::fit_to_byte_ceiling(&mut value, bounds.max_response_bytes, request);
    for _ in 0..64 {
        if fits(&value) {
            return Ok(value);
        }
        let Some(field) = ["sourceObservation", "freshnessReceipt", "detail"]
            .into_iter()
            .filter_map(|field| {
                value.get(field).filter(|node| !node.is_null()).map(|node| {
                    (
                        field,
                        serde_json::to_vec(node).map_or(0, |bytes| bytes.len()),
                    )
                })
            })
            .max_by_key(|(_, size)| *size)
            .map(|(field, _)| field)
        else {
            break;
        };
        let node = value[field].take();
        let (replacement, omitted) = match node {
            Value::String(text) if text.len() > 256 => {
                let mut keep = text.len() / 2;
                while !text.is_char_boundary(keep) {
                    keep -= 1;
                }
                let removed = text[keep..].chars().count();
                (Value::String(text[..keep].to_string()), removed)
            }
            Value::String(text) => (Value::Null, text.chars().count()),
            Value::Object(map) => (Value::Null, map.len()),
            Value::Array(list) => (Value::Null, list.len()),
            other => (other, 0),
        };
        value[field] = replacement;
        if omitted == 0 {
            break;
        }
        add_byte_ceiling_omission(&mut value, field, omitted as u64);
    }
    if fits(&value) {
        Ok(value)
    } else {
        Err(error)
    }
}

/// A receipt listing at a dotted path below the response root, such as
/// `freshnessReceipt.staleSources.paths`.
fn receipt_list<'a>(value: &'a Value, field: &str) -> Option<&'a Vec<Value>> {
    field
        .split('.')
        .try_fold(value, |node, part| node.get(part))
        .and_then(Value::as_array)
}

fn receipt_list_mut<'a>(value: &'a mut Value, field: &str) -> Option<&'a mut Vec<Value>> {
    field
        .split('.')
        .try_fold(value, |node, part| node.get_mut(part))
        .and_then(Value::as_array_mut)
}

/// Counter sitting beside a receipt listing: `<leaf><suffix>` in the listing's parent object,
/// so `invalidatedPaths` keeps `invalidatedPathsCount` at the root and `paths` gets `pathsCount`
/// beside it in `staleSources`.
fn receipt_counter<'a>(value: &'a Value, field: &str, suffix: &str) -> Option<&'a Value> {
    let (parent, leaf) = field.rsplit_once('.').unwrap_or(("", field));
    let parent_value = if parent.is_empty() {
        value
    } else {
        parent
            .split('.')
            .try_fold(value, |node, part| node.get(part))?
    };
    parent_value.get(format!("{leaf}{suffix}"))
}

fn set_receipt_counter(value: &mut Value, field: &str, suffix: &str, counter: Value) {
    let (parent, leaf) = field.rsplit_once('.').unwrap_or(("", field));
    let target = if parent.is_empty() {
        Some(value)
    } else {
        parent
            .split('.')
            .try_fold(value, |node, part| node.get_mut(part))
    };
    if let Some(target) = target {
        target[format!("{leaf}{suffix}")] = counter;
    }
}

/// Longest a status call spends observing the worktree. Status must answer at once (a
/// constant-time read of the envelope plus this bounded probe), whatever the repository or the
/// resident is doing.
const STATUS_LIVE_OBSERVATION_BUDGET: Duration = Duration::from_millis(750);

fn status(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    context.check()?;
    // Before the build's seed is committed no generation is readable: the store is absent, a
    // file without schema, a readable schema without rows, or a partly written envelope. A live
    // construction holder proves a build in flight through every one of those windows, so each
    // answers `building` without invented metadata; with no live holder each answers as before.
    if !db_path.exists() {
        return Ok(status_before_seed(request, root, db_path, "missing", None));
    }
    // Status is admission metadata, not a graph query. Reading every node,
    // edge, and file row made Pull freshness proportional to repository size.
    let connection = match store::open_store_read_only(db_path).map_err(store_error) {
        Ok(connection) => connection,
        Err(error) if error.code == "blueprint_store_corrupt" => {
            return Ok(status_before_seed(
                request,
                root,
                db_path,
                "corrupt",
                Some(error.message),
            ));
        }
        Err(error) => return Err(error),
    };
    let envelope = match store::read_generation_envelope(&connection).map_err(store_error) {
        Ok(Some(envelope)) => envelope,
        Ok(None) => return Ok(status_before_seed(request, root, db_path, "missing", None)),
        Err(error) if error.code == "blueprint_store_corrupt" => {
            return Ok(status_before_seed(
                request,
                root,
                db_path,
                "corrupt",
                Some(error.message),
            ));
        }
        Err(error) => return Err(error),
    };
    let (generation, source_observation) = match graph_metadata_from_envelope(envelope) {
        Ok(value) => value,
        Err(error) if error.code == "blueprint_store_corrupt" => {
            return Ok(status_before_seed(
                request,
                root,
                db_path,
                "corrupt",
                Some(error.message),
            ));
        }
        Err(error) => return Err(error),
    };
    // `liveObservation:false` keeps the read strictly on the sealed
    // generation basis — used by resident callers that hold their own
    // watcher/maintenance observation and must not pay a live fingerprint.
    // Default stays a staged live observation bounded by this request's
    // remaining deadline rather than a mandatory whole-worktree scan.
    let observation = if request
        .input
        .get("liveObservation")
        .and_then(Value::as_bool)
        == Some(false)
    {
        FreshnessObservation::Sealed
    } else {
        // Status answers from the envelope and the receipt. Its live observation is capped well
        // inside any request deadline, so a slow worktree or a running build never turns the
        // answer into `deadline_exceeded` (bogusyogi/rightkit#2017): evidence that does not
        // arrive in time is reported as `unknown` with `observationIncomplete`, never guessed.
        let caller_budget = request
            .input
            .get("observationBudgetMs")
            .and_then(Value::as_u64)
            .map(Duration::from_millis)
            .unwrap_or(STATUS_LIVE_OBSERVATION_BUDGET);
        FreshnessObservation::LiveBounded(
            context
                .deadline
                .remaining()
                .min(STATUS_LIVE_OBSERVATION_BUDGET)
                .min(caller_budget),
        )
    };
    let freshness = generation_freshness_receipt(
        root,
        &generation.generation_id,
        source_observation.as_ref(),
        None,
        observation,
    );
    // A batched build in flight is answered from its seed at once, never waited for
    // (bogusyogi/rightkit#2017): `building` while its builder holds the lease, and `missing` once
    // the builder is gone and the seed waits to be built again.
    let building = is_build_seed(source_observation.as_ref());
    if building && live_construction_holder(db_path)?.is_none() {
        return Ok(status_value(
            request, root, db_path, "missing", None, None, None, None,
        ));
    }
    let state = match freshness.get("freshness").and_then(Value::as_str) {
        _ if building => "building",
        Some("fresh") => "fresh",
        Some("changed_since_generation") => "stale",
        Some("unknown") => "unknown",
        _ => "unavailable",
    };
    Ok(status_value(
        request,
        root,
        db_path,
        state,
        Some(&generation),
        source_observation.as_ref(),
        None,
        Some(freshness),
    ))
}

/// The status of a store with no readable generation: `building` while a live construction holder
/// owns the lease, otherwise `state` (`missing` or `corrupt`) with its `detail`. Nothing but the
/// state is reported for a build that has not sealed its seed. A lease that cannot be read never
/// delays or fails the answer; it is treated as no live holder.
fn status_before_seed(
    request: &BlueprintRequest,
    root: &Path,
    db_path: &Path,
    state: &str,
    detail: Option<String>,
) -> Value {
    let building = matches!(live_construction_holder(db_path), Ok(Some(_)));
    if building {
        status_value(request, root, db_path, "building", None, None, None, None)
    } else {
        status_value(request, root, db_path, state, None, None, detail, None)
    }
}

fn graph_metadata_from_envelope(
    envelope: store::GenerationEnvelope,
) -> Result<(GraphGeneration, Option<Value>), BlueprintError> {
    let manifest = envelope.manifest.as_ref().ok_or_else(|| {
        BlueprintError::new(
            "blueprint_store_corrupt",
            "persisted generation manifest is missing",
        )
    })?;
    let generation_id = manifest
        .get("generationId")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_corrupt",
                "persisted generation identity is missing",
            )
        })?
        .to_owned();
    let provider = envelope
        .provider
        .as_ref()
        .and_then(|value| value.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("native-rust")
        .to_owned();
    let provider_version = envelope
        .provider
        .as_ref()
        .and_then(|value| value.get("version"))
        .and_then(Value::as_str)
        .unwrap_or("native-rust-1")
        .to_owned();
    let source_observation = envelope.source_observation.clone();
    Ok((
        GraphGeneration {
            schema_version: envelope
                .schema_version
                .unwrap_or(graph::GRAPH_SCHEMA_VERSION),
            provider,
            provider_version,
            generation_id,
            source_hash: manifest
                .get("sourceHash")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            repo_root: envelope
                .repo_root
                .as_ref()
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            complete: manifest
                .get("complete")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            nodes: Vec::new(),
            edges: Vec::new(),
            files: Vec::new(),
            truncation_reasons: manifest
                .get("truncationReasons")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            scope_skips: crate::analysis_scope::ScopeSkips::default(),
        },
        source_observation,
    ))
}

#[allow(clippy::too_many_arguments)] // flat status fields feed one JSON object; a wrapper struct would not simplify callers
fn status_value(
    request: &BlueprintRequest,
    root: &Path,
    db_path: &Path,
    state: &str,
    generation: Option<&GraphGeneration>,
    source_observation: Option<&Value>,
    detail: Option<String>,
    freshness: Option<Value>,
) -> Value {
    // The indexed revision and the current HEAD, read from the receipt (never from rows), so a
    // caller can say what the graph was built from and what the repository is at now.
    let indexed_revision = freshness
        .as_ref()
        .and_then(|receipt| receipt.pointer("/generation/indexed_revision"))
        .cloned()
        .unwrap_or(Value::Null);
    let current_head = freshness
        .as_ref()
        .and_then(|receipt| receipt.pointer("/current/vcs_revision"))
        .cloned()
        .unwrap_or(Value::Null);
    json!({
        "schemaVersion": 1,
        "operation": request.method.as_str(),
        "state": state,
        "fresh": state == "fresh",
        "indexedRevision": indexed_revision,
        "currentHead": current_head,
        "generationId": generation.map(|g| g.generation_id.clone()),
        "sourceHash": generation.map(|g| g.source_hash.clone()),
        "repoRoot": root.to_string_lossy(),
        "storePath": db_path.to_string_lossy(),
        "detail": detail,
        "complete": generation.map(|g| g.complete),
        "truncationReasons": generation.map(|g| g.truncation_reasons.clone()).unwrap_or_default(),
        "sourceObservation": source_observation.cloned(),
        "freshnessReceipt": freshness,
        // What brings the graph current, so a stale answer says how to fix it (#601).
        "refreshCommand": match state {
            "fresh" | "building" => Value::Null,
            "missing" | "corrupt" => json!("pulse blueprint build"),
            _ => json!("pulse blueprint refresh"),
        },
        // Last write to the graph store (the database and its WAL), the closest wall-clock
        // evidence of the last build or refresh: the store records no build time of its own.
        // Null when the store is absent or its time unreadable; never guessed (#555).
        "storeModifiedAtMs": store_modified_ms(db_path),
        "storeAgeSecs": store_modified_ms(db_path).map(|modified| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_millis())
                .unwrap_or(0);
            (now.saturating_sub(modified) / 1000) as u64
        }),
        // The newest attempt of the large-delta refresh: how far it got and what it kept.
        "lastRefreshAttempt": crate::refresh_progress::last_attempt(root),
    })
}

/// Newest modification time, in milliseconds since the epoch, of the graph store file and its
/// write-ahead log. `None` when neither can be read.
fn store_modified_ms(db_path: &Path) -> Option<u128> {
    let wal = {
        let mut name = db_path.as_os_str().to_owned();
        name.push("-wal");
        PathBuf::from(name)
    };
    [db_path, wal.as_path()]
        .into_iter()
        .filter_map(|path| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
        })
        .filter_map(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_millis())
        .max()
}

fn doctor(request: &BlueprintRequest, root: &Path) -> Result<Value, BlueprintError> {
    let out_dir = request
        .input
        .get("outDir")
        .and_then(Value::as_str)
        .unwrap_or(".agent");
    let diagnostics = crate::lib_operations_doctor::collect_store_diagnostics(&store_path(root));
    Ok(json!({
        "schemaVersion": diagnostics.schema_version,
        "operation": request.method.as_str(),
        "state": diagnostics.state,
        "errors": diagnostics.errors,
        "warnings": diagnostics.warnings,
        "reasons": diagnostics.reasons.iter().map(|reason| json!({"code": reason.code, "severity": reason.severity, "message": reason.message})).collect::<Vec<_>>(),
        "repoRoot": root.to_string_lossy(),
        "outDir": out_dir,
    }))
}

fn repair(request: &BlueprintRequest, root: &Path) -> Result<Value, BlueprintError> {
    let out_dir = request
        .input
        .get("outDir")
        .and_then(Value::as_str)
        .unwrap_or(".agent");
    let diagnostics = crate::lib_operations_doctor::collect_store_diagnostics(&store_path(root));
    let reasons = diagnostics
        .reasons
        .iter()
        .map(|reason| crate::lib_operations_repair::DoctorReason {
            code: reason.code.clone(),
            severity: reason.severity.clone(),
        })
        .collect::<Vec<_>>();
    let plan = crate::lib_operations_repair::build_repair_plan(
        &root.to_string_lossy(),
        out_dir,
        &diagnostics.state,
        &reasons,
    );
    Ok(json!({
        "schemaVersion": plan.schema_version,
        "operation": request.method.as_str(),
        "root": plan.root,
        "outDir": out_dir,
        "graphState": plan.graph_state,
        "actions": plan.actions.iter().map(|action| json!({"id": action.id, "kind": action.kind, "command": action.command, "reversible": action.reversible, "reason": action.reason})).collect::<Vec<_>>(),
    }))
}

fn architecture_changes(
    request: &BlueprintRequest,
    context: &RequestContext,
    root: &Path,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    context.check()?;
    let connection = store::open_store_read_only(db_path).map_err(store_error)?;
    let envelope = store::read_generation_envelope(&connection)
        .map_err(store_error)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    refuse_build_seed(db_path, envelope.source_observation.as_ref())?;
    let (generation, source_observation) = graph_metadata_from_envelope(envelope)?;
    ensure_generation_id(request, &generation.generation_id)?;
    let limit = request
        .input
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(100);
    let snapshot = request.input.get("snapshot").and_then(Value::as_str);
    let since_generation = request.input.get("sinceGeneration").and_then(Value::as_str);
    let head = request
        .input
        .get("head")
        .and_then(Value::as_str)
        .unwrap_or("HEAD");
    let treeish_pair = match request.input.get("treeish") {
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
            base.map(|value| (value, treeish_head))
        }
        _ => None,
    };
    let mut value = crate::lib_application_snapshots::changes_since_reference(
        &connection,
        root,
        snapshot,
        since_generation,
        treeish_pair,
        limit,
    )?;
    if let Value::Object(object) = &mut value {
        object.insert("view".into(), json!("changes"));
        object.insert(
            "generationId".into(),
            json!(generation.generation_id.clone()),
        );
        // One indexed lookup per stale candidate, not a load of every indexed path.
        let is_indexed = |path: &str| {
            // A failed read counts as indexed, so a stale file is never hidden by it.
            !matches!(
                connection.query_row("SELECT 1 FROM files WHERE path = ?1", [path], |_| Ok(())),
                Err(rightkit_db::rusqlite::Error::QueryReturnedNoRows)
            )
        };
        object.insert(
            "freshnessReceipt".into(),
            generation_freshness_receipt(
                root,
                &generation.generation_id,
                source_observation.as_ref(),
                Some(&is_indexed),
                FreshnessObservation::LiveBounded(context.deadline.remaining()),
            ),
        );
    }
    context.check()?;
    Ok(value)
}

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

/// Build the freshness receipt for a sealed generation. The receipt compares
/// the sealed-at basis against a bounded live VCS observation (`git rev-parse
/// HEAD` plus `git status --porcelain=v1 -z`, each time- and output-bounded),
/// so a repository edit after the last refresh surfaces as
/// `changed_since_generation` instead of an old-fresh result. Reads stay
/// non-mutating: the probe is read-only, and changed-path enumeration runs
/// lazily only when drift is detected. `indexed_paths`, when supplied,
/// confines `staleSources` to paths this generation actually indexed.
pub(crate) fn generation_freshness_receipt(
    root: &Path,
    generation_id: &str,
    source_observation: Option<&Value>,
    indexed_paths: Option<&dyn Fn(&str) -> bool>,
    observation: FreshnessObservation,
) -> Value {
    let started = Instant::now();
    let receipt = generation_freshness_receipt_untimed(
        root,
        generation_id,
        source_observation,
        indexed_paths,
        observation,
    );
    crate::answer_label::add_freshness(started.elapsed());
    receipt
}

fn generation_freshness_receipt_untimed(
    root: &Path,
    generation_id: &str,
    source_observation: Option<&Value>,
    indexed_paths: Option<&dyn Fn(&str) -> bool>,
    observation: FreshnessObservation,
) -> Value {
    let indexed_revision = source_observation
        .and_then(|value| value.get("head").or_else(|| value.get("baseCommit")))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let indexed_fingerprint = source_observation
        .and_then(|value| {
            value
                .get("statusDigest")
                .or_else(|| value.get("worktreeFingerprint"))
        })
        .and_then(Value::as_str)
        .map(str::to_owned);
    let basis = crate::freshness::GenerationFreshnessBasis {
        indexed_revision,
        indexed_worktree_fingerprint: indexed_fingerprint,
    };
    let observation_started = Instant::now();
    let (current, observation_incomplete) = match observation {
        FreshnessObservation::Sealed => (crate::freshness::CurrentSourceState::default(), false),
        FreshnessObservation::LiveBounded(budget) => {
            let state = crate::freshness_observation::observe_current_vcs_state_bounded(
                root,
                basis.indexed_revision.as_deref(),
                budget,
            );
            // HEAD was observed but the worktree fingerprint never completed:
            // incomplete evidence, distinguishable from "git absent".
            let incomplete = !state.available && state.vcs_revision.is_some();
            (state, incomplete)
        }
    };
    let live_observed = current.available;
    let enumeration_budget = match observation {
        FreshnessObservation::LiveBounded(budget) => {
            budget.saturating_sub(observation_started.elapsed())
        }
        FreshnessObservation::Sealed => Duration::ZERO,
    };
    let changed_basis = basis.clone();
    let changed_current = current.clone();
    let receipt = crate::freshness_receipt::build_freshness_receipt(
        Some(generation_id.to_owned()),
        None,
        basis,
        current,
        move || {
            crate::freshness_observation::changed_paths_for_freshness_bounded(
                root,
                &changed_basis,
                &changed_current,
                enumeration_budget,
            )
        },
        |path| indexed_paths.is_none_or(|is_indexed| is_indexed(path)),
    );
    let mut value = serde_json::to_value(receipt).unwrap_or_else(|_| json!({"schema":"BlueprintFreshnessReceiptV1","generationId":generation_id,"freshness":"unavailable"}));
    if let Value::Object(object) = &mut value {
        let sealed_at = source_observation
            .and_then(|observation| observation.get("sealedAtUnixMs"))
            .and_then(Value::as_u64);
        object.insert(
            "observationMode".into(),
            json!(if live_observed {
                "live_observation"
            } else {
                "sealed_generation"
            }),
        );
        object.insert("liveSourceObserved".into(), json!(live_observed));
        if observation_incomplete {
            object.insert("observationIncomplete".into(), json!(true));
        }
        object.insert(
            "sealedAtUnixMs".into(),
            sealed_at.map_or(Value::Null, Value::from),
        );
        object.insert(
            "ageMs".into(),
            sealed_at
                .map(|sealed| now_unix_ms().saturating_sub(sealed))
                .map_or(Value::Null, Value::from),
        );
    }
    value
}

/// Drive query-time stale-source suppression from a freshness receipt. A
/// `changed_since_generation` verdict marks every changed path stale for the
/// served generation; an incomplete enumeration suppresses the whole
/// generation rather than guessing which rows remain trustworthy. Other
/// verdicts leave the request untouched.
fn apply_freshness_suppression(request: &mut BlueprintRequest, receipt: &Value) {
    if receipt.get("freshness").and_then(Value::as_str) != Some("changed_since_generation") {
        return;
    }
    let stale = receipt.get("staleSources");
    let paths = stale
        .and_then(|value| value.get("paths"))
        .cloned()
        .unwrap_or_else(|| json!([]));
    let whole_generation = stale
        .and_then(|value| value.get("complete"))
        .and_then(Value::as_bool)
        == Some(false);
    if !request.input.is_object() {
        request.input = json!({});
    }
    request.input["staleSourcePaths"] = paths;
    request.input["staleWholeGeneration"] = json!(whole_generation);
}

pub(crate) fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub(crate) fn open_store(path: &Path) -> Result<rightkit_db::rusqlite::Connection, BlueprintError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            BlueprintError::new("blueprint_store_unavailable", error.to_string())
        })?;
    }
    store::open_store(Some(path)).map_err(store_error)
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

fn delta_error(
    context: &RequestContext,
    error: delta_store::ApplyFileDeltaError,
) -> BlueprintError {
    match error {
        delta_store::ApplyFileDeltaError::Cancelled if context.cancellation.deadline_expired() => {
            BlueprintError::deadline()
        }
        delta_store::ApplyFileDeltaError::Cancelled => BlueprintError::cancelled(),
        error => BlueprintError::new("blueprint_delta_failed", error.to_string()),
    }
}

fn post_apply_status(db_path: &Path) -> Result<PostApplyStatus, BlueprintError> {
    let connection = store::open_store_read_only(db_path).map_err(store_error)?;
    let envelope = store::read_generation_envelope(&connection)
        .map_err(store_error)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    let manifest = envelope.manifest.unwrap_or(Value::Null);
    let files: i64 = connection
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .map_err(|error| store_error(store::StoreError::Sqlite(error)))?;
    Ok(PostApplyStatus {
        generation_id: manifest
            .get("generationId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        source_hash: manifest
            .get("sourceHash")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        complete: manifest
            .get("complete")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        truncation_reasons: manifest
            .get("truncationReasons")
            .cloned()
            .unwrap_or_else(|| json!([])),
        nodes: manifest
            .pointer("/counts/nodes")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        edges: manifest
            .pointer("/counts/edges")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        files: files as u64,
        source_observation: envelope.source_observation.unwrap_or(Value::Null),
    })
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

/// The whole stored generation for findings and document truth, which read store rows directly. It
/// takes the same refusal and the same one-over-budget-copy discipline as `load_current_shared`: a
/// typed refusal above the row limit, one such load at a time, and none beside a held
/// over-budget copy. The copy is reserved before the load and registered before the reservation
/// ends, so a build or another over-budget load never sees a gap in which it could run beside it.
fn load_stored_generation_bounded(
    db_path: &Path,
) -> Result<Arc<store::Generation>, BlueprintError> {
    let connection = store::open_store_read_only(db_path).map_err(store_error)?;
    let (stored_nodes, stored_edges) =
        store::stored_graph_rows(&connection).map_err(store_error)?;
    refuse_oversized_query_load(stored_nodes.saturating_add(stored_edges))?;
    let generation =
        crate::memory::load_held(TRANSIENT_RELEASE_WAIT, generation_busy_error, || {
            store::load_generation(&connection).map_err(store_error)
        })?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    refuse_build_seed(db_path, generation.source_observation.as_ref())?;
    Ok(generation)
}

fn generation_busy_error(held: usize) -> BlueprintError {
    let mut error = BlueprintError::new(
        "blueprint_generation_busy",
        "another over-budget Blueprint generation is still in use; retry when it finishes",
    );
    error.details = Some(json!({"heldGenerations": held}));
    error
}

fn refuse_oversized_query_load(rows: u64) -> Result<(), BlueprintError> {
    if rows <= MAX_QUERY_LOAD_ROWS {
        return Ok(());
    }
    let mut error = BlueprintError::new(
        "blueprint_generation_too_large",
        format!(
            "stored generation of {rows} rows is above the {MAX_QUERY_LOAD_ROWS}-row query limit; answered without loading it"
        ),
    );
    error.details = Some(json!({"rows": rows, "limitRows": MAX_QUERY_LOAD_ROWS}));
    Err(error)
}

/// The whole stored generation, materialised, for a reader that needs every row. `rows` is the
/// stored row count the caller already read. A refresh reads through `refresh_view` instead and a
/// routine query through `indexed_read` (#635).
fn load_current_with_observation(
    path: &Path,
    rows: u64,
) -> Result<(GraphGeneration, Option<Value>), BlueprintError> {
    refuse_oversized_query_load(rows)?;
    let connection = store::open_store_read_only(path).map_err(store_error)?;
    let generation = crate::memory::without_copy_wait(|| store::load_generation(&connection))
        .map_err(store_error)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    let observation = generation.source_observation.clone();
    from_store_generation(generation).map(|graph| (graph, observation))
}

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

fn cached_bytes(entry: &(PathBuf, CachedGeneration)) -> u64 {
    crate::memory::cache_slot_bytes(entry.1 .1.nodes.len() + entry.1 .1.edges.len())
}

/// Drops what the cache policy names (idle past `GENERATION_CACHE_IDLE`, then least recently used
/// over `GENERATION_CACHE_BYTE_BUDGET`) and returns the freed pages to the OS. Returns whether
/// anything was dropped.
fn evict_cached_generations(cache: &mut Vec<(PathBuf, CachedGeneration)>) -> bool {
    let now = Instant::now();
    let slots: Vec<crate::memory::CacheSlot> = cache
        .iter()
        .map(|entry| crate::memory::CacheSlot {
            bytes: cached_bytes(entry),
            idle: now.saturating_duration_since(entry.1 .3),
        })
        .collect();
    let evict = crate::memory::cache_evictions(
        &slots,
        crate::memory::GENERATION_CACHE_BYTE_BUDGET,
        crate::memory::GENERATION_CACHE_IDLE,
    );
    if evict.is_empty() {
        return false;
    }
    let mut index = 0;
    cache.retain(|_| {
        let keep = !evict.contains(&index);
        index += 1;
        keep
    });
    true
}

/// The resident process has no request to evict on once queries stop, so one sweeper thread
/// (started with the first cached generation) applies the idle rule while it sleeps.
fn start_generation_cache_sweeper() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("blueprint-generation-cache-sweep".to_string())
            .spawn(|| loop {
                std::thread::sleep(GENERATION_CACHE_SWEEP);
                let evicted = match generation_cache().lock() {
                    Ok(mut cache) => evict_cached_generations(&mut cache),
                    Err(_) => false,
                };
                if evicted {
                    crate::memory::release_unused_memory();
                }
            });
    });
}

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

fn generation_cache() -> &'static Mutex<Vec<(PathBuf, CachedGeneration)>> {
    static CACHE: OnceLock<Mutex<Vec<(PathBuf, CachedGeneration)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

type TransientGeneration = (
    PathBuf,
    store::GenerationEnvelope,
    std::sync::Weak<GraphGeneration>,
    Option<Value>,
);

fn transient_generations() -> &'static Mutex<Vec<TransientGeneration>> {
    static TRANSIENT: OnceLock<Mutex<Vec<TransientGeneration>>> = OnceLock::new();
    TRANSIENT.get_or_init(|| Mutex::new(Vec::new()))
}

/// Taken by a whole-graph read of a generation that fits the cache and missed it, so two
/// concurrent readers never each materialise the same generation: the second waits, then reuses the
/// first's copy. Always taken before `full_graph_guard`, never inside it.
fn query_load_guard() -> std::sync::MutexGuard<'static, ()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Taken instead of `query_load_guard` by a whole-graph read of a generation above the cache
/// budget. It is a separate gate so the bounded wait for a held over-budget copy never stalls a
/// reader of a small repository. Never taken while `query_load_guard` is held, nor the reverse.
fn over_budget_load_guard() -> std::sync::MutexGuard<'static, ()> {
    crate::memory::over_budget_load_guard()
}

/// A generation too large to retain is still shared while any caller holds it. The registry keeps
/// only a weak handle, so it never extends the life of the copy.
fn remember_transient_generation(
    path: &Path,
    envelope: &store::GenerationEnvelope,
    generation: &Arc<GraphGeneration>,
    observation: &Option<Value>,
) {
    if let Ok(mut transient) = transient_generations().lock() {
        transient
            .retain(|(cached_path, _, weak, _)| cached_path != path && weak.strong_count() > 0);
        transient.push((
            path.to_path_buf(),
            envelope.clone(),
            Arc::downgrade(generation),
            observation.clone(),
        ));
    }
}

const TRANSIENT_RELEASE_WAIT: Duration = Duration::from_secs(20);

/// An over-budget generation is held by its callers, not by the cache, so the load gate alone
/// cannot stop a second one from being materialised beside it. Before loading another, wait
/// (bounded) until no earlier one is still held; a held copy past the wait is a typed refusal
/// rather than a second multi-GB copy.
fn wait_for_idle_transient() -> Result<(), BlueprintError> {
    let held = crate::memory::wait_over_budget_copies_released(TRANSIENT_RELEASE_WAIT);
    if held == 0 {
        return Ok(());
    }
    Err(generation_busy_error(held))
}

fn reuse_loaded_generation(
    path: &Path,
    envelope: &store::GenerationEnvelope,
) -> Option<(Arc<GraphGeneration>, Option<Value>)> {
    if let Ok(mut cache) = generation_cache().lock() {
        let evicted = evict_cached_generations(&mut cache);
        let hit = cache
            .iter_mut()
            .find(|(cached_path, _)| cached_path == path)
            .and_then(|(_, entry)| {
                if entry.0 == *envelope {
                    entry.3 = Instant::now();
                    Some((Arc::clone(&entry.1), entry.2.clone()))
                } else {
                    None
                }
            });
        drop(cache);
        if evicted {
            crate::memory::release_unused_memory();
        }
        if hit.is_some() {
            return hit;
        }
    }
    let mut transient = transient_generations().lock().ok()?;
    transient.retain(|(_, _, weak, _)| weak.strong_count() > 0);
    transient
        .iter()
        .find(|(cached_path, held, _, _)| cached_path == path && held == envelope)
        .and_then(|(_, _, weak, observation)| {
            weak.upgrade()
                .map(|generation| (generation, observation.clone()))
        })
}

pub(crate) fn load_current_shared(
    path: &Path,
) -> Result<(Arc<GraphGeneration>, Option<Value>), BlueprintError> {
    if !path.exists() {
        return Err(BlueprintError::new(
            "blueprint_store_missing",
            "no persisted Blueprint generation exists",
        ));
    }
    let connection = store::open_store_read_only(path).map_err(store_error)?;
    let envelope = store::read_generation_envelope(&connection)
        .map_err(store_error)?
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_missing",
                "no persisted Blueprint generation exists",
            )
        })?;
    drop(connection);
    refuse_build_seed(path, envelope.source_observation.as_ref())?;
    if let Some(hit) = reuse_loaded_generation(path, &envelope) {
        return Ok(hit);
    }
    let rows = {
        let connection = store::open_store_read_only(path).map_err(store_error)?;
        let (stored_nodes, stored_edges) =
            store::stored_graph_rows(&connection).map_err(store_error)?;
        stored_nodes.saturating_add(stored_edges)
    };
    refuse_oversized_query_load(rows)?;
    let over_budget = !crate::memory::cache_admits(
        crate::memory::cache_slot_bytes(rows as usize),
        crate::memory::GENERATION_CACHE_BYTE_BUDGET,
    );
    let _one_load = if over_budget {
        None
    } else {
        Some(query_load_guard())
    };
    let _one_over_budget_load = if over_budget {
        Some(over_budget_load_guard())
    } else {
        None
    };
    if let Some(hit) = reuse_loaded_generation(path, &envelope) {
        return Ok(hit);
    }
    let reservation = if over_budget {
        wait_for_idle_transient()?;
        Some(crate::memory::reserve_over_budget_copy())
    } else {
        None
    };
    let (generation, observation) = load_current_with_observation(path, rows)?;
    let generation = Arc::new(generation);
    let bytes = crate::memory::cache_slot_bytes(generation.nodes.len() + generation.edges.len());
    if !crate::memory::cache_admits(bytes, crate::memory::GENERATION_CACHE_BYTE_BUDGET) {
        if let Ok(mut cache) = generation_cache().lock() {
            cache.retain(|(cached_path, _)| cached_path != path);
        }
        crate::memory::release_unused_memory();
        remember_transient_generation(path, &envelope, &generation, &observation);
        let held: Arc<dyn std::any::Any + Send + Sync> = generation.clone();
        match reservation {
            Some(reservation) => reservation.register(&held),
            None => crate::memory::register_over_budget_copy(&held),
        }
        return Ok((generation, observation));
    }
    if let Ok(mut cache) = generation_cache().lock() {
        cache.retain(|(cached_path, _)| cached_path != path);
        cache.push((
            path.to_path_buf(),
            (
                envelope,
                Arc::clone(&generation),
                observation.clone(),
                Instant::now(),
            ),
        ));
        evict_cached_generations(&mut cache);
        drop(cache);
        crate::memory::release_unused_memory();
        start_generation_cache_sweeper();
    }
    Ok((generation, observation))
}

pub(crate) fn ensure_generation(
    request: &BlueprintRequest,
    generation: &GraphGeneration,
) -> Result<(), BlueprintError> {
    ensure_generation_id(request, &generation.generation_id)
}

fn ensure_generation_id(
    request: &BlueprintRequest,
    generation_id: &str,
) -> Result<(), BlueprintError> {
    if let Some(expected) = request
        .generation
        .as_deref()
        .or_else(|| request.input.get("generation").and_then(Value::as_str))
    {
        if expected != generation_id {
            return Err(BlueprintError::generation_mismatch(
                expected,
                generation_id.to_owned(),
            ));
        }
    }
    Ok(())
}

/// `export --format html` (#556): write the self-contained Blueprint map of the loaded generation
/// to `map.html` in the graph directory beside the store (`graph_dir`), and answer with where it went. The page is a
/// derived file; the answer carries its path and size, never the page, so the response stays
/// inside its byte bound.
fn export_html_map(
    request: &BlueprintRequest,
    context: &RequestContext,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let format = request
        .input
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or("html");
    if format == "mermaid" {
        return export_mermaid(request, context, db_path);
    }
    if format != "html" {
        return Err(BlueprintError::invalid(format!(
            "unsupported export format: {format}"
        )));
    }
    let (generation, _) = load_current_shared(db_path)?;
    ensure_generation(request, &generation)?;
    context.check()?;
    let page = crate::html_map::render(
        &generation.generation_id,
        &generation.provider,
        generation.complete,
        &generation.nodes,
        &generation.edges,
    );
    context.check()?;
    let out = db_path.with_file_name("map.html");
    // Each call writes its own temp file, so concurrent exports cannot interleave one page.
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = db_path.with_file_name(format!("map.html.{}-{sequence}.tmp", std::process::id()));
    fs::write(&tmp, page.as_bytes())
        .and_then(|()| fs::rename(&tmp, &out))
        .map_err(|error| BlueprintError::new("blueprint_map_write_failed", error.to_string()))?;
    Ok(json!({
        "kind": "html-map",
        "generationId": generation.generation_id,
        "complete": generation.complete,
        "path": out.to_string_lossy(),
        "bytes": page.len(),
        "nodeCount": generation.nodes.len(),
        "edgeCount": generation.edges.len(),
    }))
}

fn export_mermaid(
    request: &BlueprintRequest,
    context: &RequestContext,
    db_path: &Path,
) -> Result<Value, BlueprintError> {
    let (generation, _) = load_current_shared(db_path)?;
    ensure_generation(request, &generation)?;
    context.check()?;
    let limit = request
        .input
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(60)
        .min(context.bounds.max_paths as u64)
        .max(1) as usize;
    let text = crate::traverse_store::graph_mermaid(
        &generation,
        "architecture",
        &crate::traverse_store::TraverseOptions::default(),
        limit,
    );
    let answer = json!({
        "schemaVersion": 1,
        "kind": "mermaid",
        "view": "architecture",
        "generationId": generation.generation_id,
        "complete": generation.complete,
        "text": text,
    });
    context.check()?;
    crate::export::ensure_response_bytes(&answer, context)?;
    Ok(answer)
}

/// Replace the `not_evaluated` placeholders of an architecture summary answer with the five
/// orientation sections (`owner`, `component`, `config`, `governingClaims`,
/// `derivedConstraints`) for the anchor the request resolved to. A named architecture view carries
/// none of the keys and is left as it is.
fn fill_orientation_sections(
    result: &mut Value,
    generation: &GraphGeneration,
    root: &Path,
    db_path: &Path,
) {
    let Some(object) = result.as_object_mut() else {
        return;
    };
    if !object.contains_key("derivedConstraints") {
        return;
    }
    let anchor = object
        .get("resolution")
        .and_then(|resolution| resolution.pointer("/resolved/id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let connection = store::open_store_read_only(db_path).ok();
    let sources = crate::orientation_sections::OrientationSources {
        root,
        generation,
        connection: connection.as_ref(),
    };
    for (key, section) in crate::orientation_sections::sections(&sources, anchor.as_deref()) {
        object.insert(key.to_owned(), section);
    }
}

/// Bring the stored document projection (documents, claims, claim-code edges, supersession) up to
/// the published generation. A projection that cannot be produced is reported in the answer as
/// `state: failed` with its code; it never fails the build or refresh that published the graph.
fn ensure_document_projection(root: &Path, db_path: &Path, context: &RequestContext) -> Value {
    match refresh_document_projection(root, db_path, context) {
        Ok(summary) => summary,
        Err(error) => json!({"state": "failed", "code": error.code, "message": error.message}),
    }
}

fn refresh_document_projection(
    root: &Path,
    db_path: &Path,
    context: &RequestContext,
) -> Result<Value, BlueprintError> {
    let (generation_id, fingerprint, projection) = {
        let connection = store::open_store_read_only(db_path).map_err(store_error)?;
        let envelope = store::read_generation_envelope(&connection)
            .map_err(store_error)?
            .ok_or_else(|| {
                BlueprintError::new(
                    "blueprint_store_missing",
                    "no persisted Blueprint generation exists",
                )
            })?;
        let generation_id = envelope.generation_id().unwrap_or_default().to_owned();
        let source_hash = envelope
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.get("sourceHash"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let fingerprint = format!(
            "v{}:{generation_id}:{source_hash}",
            crate::doc_claims::PROJECTION_VERSION
        );
        let stored = store::document_projection_fingerprint(&connection).map_err(store_error)?;
        if stored.as_deref() == Some(fingerprint.as_str()) {
            return Ok(json!({"state": "current", "generationId": generation_id}));
        }
        let projection = crate::doc_claims::project(&connection, root, &generation_id, context)?;
        (generation_id, fingerprint, projection)
    };
    context.check()?;
    let summary = json!({
        "state": "projected",
        "generationId": generation_id,
        "documents": projection.documents.len(),
        "claims": projection.claims.len(),
        "claimCodeEdges": projection.claim_code_edges.len(),
        "supports": projection.edge_count("supports"),
        "contradicts": projection.edge_count("contradicts"),
        "missingReferences": projection.edge_count("missing_reference"),
        "supersession": projection.document_supersession.len(),
        "omissions": projection.omissions,
    });
    let mut connection = open_store(db_path)?;
    store::replace_document_projection(
        &mut connection,
        &generation_id,
        &fingerprint,
        store::DocumentProjectionRows {
            documents: projection.documents,
            claims: projection.claims,
            claim_code_edges: projection.claim_code_edges,
            document_supersession: projection.document_supersession,
        },
    )
    .map_err(store_error)?;
    Ok(summary)
}

fn to_store_generation(
    graph: &GraphGeneration,
    source_observation: Value,
    source_aggregate: &crate::refresh_view::SourceAggregate,
) -> Generation {
    Generation {
        schema_version: Some(graph.schema_version),
        provider: Some(json!({"id": graph.provider, "version": graph.provider_version})),
        manifest: Some(
            json!({"generationId": graph.generation_id, "sourceHash": graph.source_hash, "configDigest": crate::graph::config_digest_for_generation(graph), "complete": graph.complete, "truncationReasons": graph.truncation_reasons}),
        ),
        repo_root: Some(json!(graph.repo_root)),
        augmentation: None,
        source_observation: Some(source_observation),
        nodes: graph
            .nodes
            .iter()
            .map(crate::graph::node_store_value)
            .collect(),
        edges: graph
            .edges
            .iter()
            .filter_map(|value| serde_json::to_value(value).ok())
            .collect(),
        file_reports: graph
            .files
            .iter()
            .filter_map(|value| serde_json::to_value(value).ok())
            .collect(),
        documents: None,
        claims: None,
        claim_code_edges: None,
        document_supersession: None,
        extra: std::collections::BTreeMap::from([(
            crate::refresh_view::SOURCE_AGGREGATE_KEY.to_owned(),
            source_aggregate.to_value(),
        )]),
    }
}

fn from_store_generation(value: Generation) -> Result<GraphGeneration, BlueprintError> {
    let manifest = value.manifest.as_ref().ok_or_else(|| {
        BlueprintError::new(
            "blueprint_store_corrupt",
            "persisted generation manifest is missing",
        )
    })?;
    let generation_id = manifest
        .get("generationId")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            BlueprintError::new(
                "blueprint_store_corrupt",
                "persisted generation identity is missing",
            )
        })?
        .to_owned();
    let provider = value
        .provider
        .as_ref()
        .and_then(|v| v.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("native-rust")
        .to_owned();
    let provider_version = value
        .provider
        .as_ref()
        .and_then(|v| v.get("version"))
        .and_then(Value::as_str)
        .unwrap_or("native-rust-1")
        .to_owned();
    Ok(GraphGeneration {
        schema_version: value.schema_version.unwrap_or(graph::GRAPH_SCHEMA_VERSION),
        provider,
        provider_version,
        generation_id,
        source_hash: manifest
            .get("sourceHash")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        repo_root: value
            .repo_root
            .as_ref()
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        complete: manifest
            .get("complete")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        nodes: value
            .nodes
            .into_iter()
            .map(graph_node_from_store)
            .collect::<Result<_, _>>()?,
        edges: value
            .edges
            .into_iter()
            .map(graph_edge_from_store)
            .collect::<Result<_, _>>()?,
        files: value
            .file_reports
            .into_iter()
            .map(serde_json::from_value)
            .collect::<Result<_, _>>()
            .map_err(|e| BlueprintError::new("blueprint_store_corrupt", e.to_string()))?,
        truncation_reasons: manifest
            .get("truncationReasons")
            .and_then(Value::as_array)
            .map(|v| {
                v.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        scope_skips: crate::analysis_scope::ScopeSkips::default(),
    })
}

pub(crate) fn graph_node_from_store(
    value: Value,
) -> Result<crate::model::GraphNode, BlueprintError> {
    let Value::Object(mut object) = value else {
        return Err(BlueprintError::new(
            "blueprint_store_corrupt",
            "persisted graph node is not an object",
        ));
    };
    object.retain(|key, _| {
        matches!(
            key.as_str(),
            "id" | "kind" | "path" | "name" | "generationId" | "evidence"
        )
    });
    serde_json::from_value(Value::Object(object))
        .map_err(|error| BlueprintError::new("blueprint_store_corrupt", error.to_string()))
}

pub(crate) fn graph_edge_from_store(
    value: Value,
) -> Result<crate::model::GraphEdge, BlueprintError> {
    let Value::Object(mut object) = value else {
        return Err(BlueprintError::new(
            "blueprint_store_corrupt",
            "persisted graph edge is not an object",
        ));
    };
    object.retain(|key, _| {
        matches!(
            key.as_str(),
            "id" | "kind" | "source" | "target" | "generationId" | "evidence"
        )
    });
    serde_json::from_value(Value::Object(object))
        .map_err(|error| BlueprintError::new("blueprint_store_corrupt", error.to_string()))
}

pub(crate) fn store_error(error: StoreError) -> BlueprintError {
    let code = match &error {
        StoreError::GenerationNotFound | StoreError::GenerationMismatch { .. } => {
            "blueprint_store_missing"
        }
        StoreError::GenerationTooLarge { .. } => "blueprint_generation_too_large",
        StoreError::Sqlite(inner) if sqlite_lock_contention(inner) => "blueprint_store_busy",
        StoreError::Sqlite(_)
        | StoreError::Migration(_)
        | StoreError::Json(_)
        | StoreError::InvalidGeneration(_)
        | StoreError::Path(_) => "blueprint_store_corrupt",
    };
    let mut failure = BlueprintError::new(code, error.to_string());
    if let StoreError::GenerationTooLarge { rows, limit } = &error {
        failure.details = Some(json!({"rows": rows, "limitRows": limit}));
    }
    failure
}

/// A lock another connection holds: the store is intact and the request can be retried.
fn sqlite_lock_contention(error: &rightkit_db::rusqlite::Error) -> bool {
    matches!(
        error,
        rightkit_db::rusqlite::Error::SqliteFailure(failure, _)
            if matches!(
                failure.code,
                rightkit_db::rusqlite::ErrorCode::DatabaseBusy
                    | rightkit_db::rusqlite::ErrorCode::DatabaseLocked
            )
    )
}

#[cfg(test)]
mod store_error_tests {
    use super::*;

    #[test]
    fn a_locked_store_is_retryable_not_corrupt() {
        let busy = rightkit_db::rusqlite::ffi::Error {
            code: rightkit_db::rusqlite::ErrorCode::DatabaseBusy,
            extended_code: 5,
        };
        let error = store_error(StoreError::Sqlite(
            rightkit_db::rusqlite::Error::SqliteFailure(busy, None),
        ));
        assert_eq!(error.code, "blueprint_store_busy");
    }
}
