//! The four-part answer label and the per-stage timing of an answer (Blueprint 01.5, 01.9).
//!
//! Every read answer carries an `answerLabel` with four parts, and none claims more than was
//! checked:
//!
//! - `freshness`: do the cited files still hash to the indexed bytes (`fresh`, `stale`,
//!   `unverified`, `unknown`)? It maps the freshness receipt; it adds no new check.
//! - `coverage`: how much of the scope was parsed (the generation's completeness and truncation).
//! - `scope`: what the engine never reads: the secret-file deny list, the repository's
//!   `.blueprintignore` patterns and the counts of files skipped (no paths).
//! - `precision`: the edges in the answer, counted by confidence tier and by proposed rank.
//! - `completeness`: could a relationship have been missed? `lower_bound` with named causes, or
//!   `ranked` for similarity-ordered answers. `exact` is never produced: it needs a certificate
//!   (package 02.11 defines the contract, 07.2 issues them), and this engine issues none.
//!
//! Every answer also carries `timing`: microseconds spent in each stage (process start,
//! connection, freshness check, query, serialization). The stages add up to the wall-clock time
//! of the call by construction, because the query stage is the remainder of the engine's call
//! after the other measured stages are taken out.

use crate::model::Operation;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Version of the `answerLabel` and `timing` shapes.
pub const LABEL_SCHEMA_VERSION: u32 = 1;

/// Most JSON nodes the precision count walks; an answer is already bounded, this only guards
/// a pathological one.
const PRECISION_WALK_LIMIT: usize = 500_000;

/// What the engine learned about the generation while answering, noted by the query path and
/// read once when the label is built.
#[derive(Debug, Clone, Default)]
pub(crate) struct CoverageNote {
    pub files_indexed: usize,
    pub complete: bool,
    pub truncation_reasons: Vec<String>,
}

#[derive(Default)]
struct CallNotes {
    connection: Duration,
    freshness: Duration,
    coverage: Option<CoverageNote>,
    scope: Option<Value>,
}

thread_local! {
    static NOTES: RefCell<CallNotes> = RefCell::new(CallNotes::default());
}

/// Start a call: forget what an earlier call on this thread noted.
pub(crate) fn begin_call() {
    NOTES.with(|notes| *notes.borrow_mut() = CallNotes::default());
}

/// Add time spent opening a store connection.
pub(crate) fn add_connection(elapsed: Duration) {
    NOTES.with(|notes| {
        let mut notes = notes.borrow_mut();
        notes.connection = notes.connection.saturating_add(elapsed);
    });
}

/// Add time spent in the freshness check.
pub(crate) fn add_freshness(elapsed: Duration) {
    NOTES.with(|notes| {
        let mut notes = notes.borrow_mut();
        notes.freshness = notes.freshness.saturating_add(elapsed);
    });
}

/// Note the coverage of the generation the answer was read from.
pub(crate) fn note_coverage(note: CoverageNote) {
    NOTES.with(|notes| notes.borrow_mut().coverage = Some(note));
}

/// Note the analysis scope (secret deny list, repository exclude list, skip counts) of the root.
pub(crate) fn note_scope(scope: Value) {
    NOTES.with(|notes| notes.borrow_mut().scope = Some(scope));
}

/// Take the analysis scope noted during this call, if any.
pub(crate) fn take_scope() -> Option<Value> {
    NOTES.with(|notes| notes.borrow_mut().scope.take())
}

fn take_notes() -> CallNotes {
    NOTES.with(|notes| std::mem::take(&mut *notes.borrow_mut()))
}

/// First instant the engine was entered in this process. In a one-shot process this is the
/// process's own first call; in a resident it is only the first request.
fn first_entry(entered: Instant) -> Instant {
    static FIRST: OnceLock<Instant> = OnceLock::new();
    *FIRST.get_or_init(|| entered)
}

/// True for an answer that carries the four-part label.
pub(crate) fn labelled(method: Operation) -> bool {
    matches!(
        method,
        Operation::Search
            | Operation::Resolve
            | Operation::Recall
            | Operation::Expand
            | Operation::Impact
            | Operation::Path
            | Operation::Architecture
            | Operation::Neighborhood
            | Operation::Traverse
            | Operation::Changes
            | Operation::Status
            | Operation::DbStatus
    )
}

/// True for an answer that carries `timing`. A build or refresh is excluded: its answer is
/// replayed to concurrent callers, and its stages are the refresh phases, not these five.
pub(crate) fn timed(method: Operation) -> bool {
    !matches!(
        method,
        Operation::Build | Operation::Refresh | Operation::Export
    )
}

/// Attach the label to an answer object. A result that is not an object is left alone.
pub(crate) fn attach_label(
    result: &mut Value,
    method: Operation,
    coverage: Option<CoverageNote>,
    scope: Option<Value>,
) {
    let label = build_label(result, method, coverage.as_ref(), scope);
    if let Value::Object(object) = result {
        object.insert("answerLabel".into(), label);
    }
}

/// Take the coverage noted during this call, if the query path noted one.
pub(crate) fn take_coverage() -> Option<CoverageNote> {
    NOTES.with(|notes| notes.borrow_mut().coverage.take())
}

/// Attach `timing`. `entered` is when the engine call began and `serialization` the time spent
/// fitting and labelling the answer. `process_started_at_unix_ms` is the caller's own measure of
/// when its process began (optional); without it process start is reported as unmeasured, `0`.
pub(crate) fn attach_timing(
    result: &mut Value,
    entered: Instant,
    serialization: Duration,
    process_started_at_unix_ms: Option<u64>,
) {
    let notes = take_notes();
    let total = entered.elapsed();
    let _ = first_entry(entered);
    let (process_start, measured) = match process_started_at_unix_ms {
        Some(started) => {
            let now = crate::engine::now_unix_ms();
            // Bounded by the clock: a start in the future or an absurd past is not a measure.
            let delta = now.saturating_sub(started);
            if started <= now && delta <= 600_000 {
                (Duration::from_millis(delta), true)
            } else {
                (Duration::ZERO, false)
            }
        }
        None => (Duration::ZERO, false),
    };
    let connection = notes.connection.min(total);
    let freshness = notes.freshness.min(total.saturating_sub(connection));
    let serialization = serialization.min(total.saturating_sub(connection + freshness));
    let query = total.saturating_sub(connection + freshness + serialization);
    let micros = |value: Duration| u64::try_from(value.as_micros()).unwrap_or(u64::MAX);
    let stages = json!({
        "processStartUs": micros(process_start),
        "connectionUs": micros(connection),
        "freshnessUs": micros(freshness),
        "queryUs": micros(query),
        "serializationUs": micros(serialization),
    });
    let total_us = micros(process_start)
        .saturating_add(micros(connection))
        .saturating_add(micros(freshness))
        .saturating_add(micros(query))
        .saturating_add(micros(serialization));
    if let Value::Object(object) = result {
        object.insert(
            "timing".into(),
            json!({
                "schemaVersion": LABEL_SCHEMA_VERSION,
                "unit": "us",
                "stages": stages,
                "totalUs": total_us,
                "processStartMeasured": measured,
            }),
        );
    }
}

fn build_label(
    result: &Value,
    method: Operation,
    coverage: Option<&CoverageNote>,
    scope: Option<Value>,
) -> Value {
    let freshness = freshness_part(result);
    let coverage_part = coverage_part(result, coverage);
    let (precision, by_tier) = precision_part(result);
    let completeness = completeness_part(result, method, &freshness, &coverage_part, &by_tier);
    json!({
        "schemaVersion": LABEL_SCHEMA_VERSION,
        "freshness": freshness,
        "coverage": coverage_part,
        "scope": scope.unwrap_or(Value::Null),
        "precision": precision,
        "completeness": completeness,
    })
}

/// The freshness label: the receipt's state, refined by the answer-time hash check of the cited
/// files when the engine ran one (02.5).
fn freshness_part(result: &Value) -> Value {
    let base = receipt_freshness_part(result);
    match result.get("citedHashCheck") {
        Some(check) => crate::answer_verify::refine(base, check),
        None => base,
    }
}

fn receipt_freshness_part(result: &Value) -> Value {
    let receipt = result.get("freshnessReceipt");
    let state = receipt
        .and_then(|receipt| receipt.get("freshness"))
        .and_then(Value::as_str);
    let live = receipt
        .and_then(|receipt| receipt.get("liveSourceObserved"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    match state {
        Some("fresh") if live => json!({"state": "fresh"}),
        Some("changed_since_generation") => {
            let paths = receipt
                .and_then(|receipt| receipt.pointer("/staleSources/paths"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let count = receipt
                .and_then(|receipt| receipt.pointer("/staleSources/pathsCount"))
                .and_then(Value::as_u64)
                .unwrap_or(paths.len() as u64);
            json!({"state": "stale", "stalePaths": paths, "stalePathCount": count})
        }
        // Fresh was claimed without a live observation, or the observation was cut short:
        // nothing was verified, so nothing is called fresh.
        Some("fresh") => json!({"state": "unverified", "reason": "no_live_observation"}),
        _ => json!({"state": "unknown"}),
    }
}

fn coverage_part(result: &Value, coverage: Option<&CoverageNote>) -> Value {
    if let Some(note) = coverage {
        return json!({
            "known": true,
            "filesIndexed": note.files_indexed,
            "complete": note.complete,
            "truncationReasons": note.truncation_reasons,
        });
    }
    match result.get("complete").and_then(Value::as_bool) {
        Some(complete) => json!({
            "known": true,
            "complete": complete,
            "truncationReasons": result.get("truncationReasons").cloned().unwrap_or_else(|| json!([])),
        }),
        None => json!({"known": false}),
    }
}

/// Counts of the edges an answer carries, by tier and by proposed rank. The rank table is the
/// pack's proposal (architecture, "Edge tiers"), reported as a convenience until 00.6 confirms it.
fn precision_part(result: &Value) -> (Value, BTreeMap<String, u64>) {
    let mut by_tier = BTreeMap::<String, u64>::new();
    let mut budget = PRECISION_WALK_LIMIT;
    count_tiers(result, &mut by_tier, &mut budget);
    let mut by_rank = BTreeMap::<String, u64>::new();
    for (tier, count) in &by_tier {
        let rank = match tier.as_str() {
            "EXACT_RESOLUTION" => "4",
            "SAME_FILE_LEXICAL" => "3",
            "CROSS_FILE_HEURISTIC" => "2",
            "UNRESOLVED" => "0",
            _ => "unranked",
        };
        *by_rank.entry(rank.to_owned()).or_insert(0) += count;
    }
    let total: u64 = by_tier.values().sum();
    let part = json!({
        "edgesCounted": total,
        "byTier": by_tier,
        "byRank": by_rank,
        "walkTruncated": budget == 0,
    });
    (part, by_tier)
}

fn count_tiers(value: &Value, counts: &mut BTreeMap<String, u64>, budget: &mut usize) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    match value {
        Value::Object(object) => {
            if let Some(tier) = object.get("confidenceTier").and_then(Value::as_str) {
                *counts.entry(tier.to_owned()).or_insert(0) += 1;
            }
            for (key, child) in object {
                // Receipts and the label itself describe the answer; they hold no answer edges.
                if matches!(
                    key.as_str(),
                    "freshnessReceipt" | "sourceObservation" | "answerLabel" | "overlay"
                ) {
                    continue;
                }
                count_tiers(child, counts, budget);
            }
        }
        Value::Array(items) => {
            for item in items {
                count_tiers(item, counts, budget);
            }
        }
        _ => {}
    }
}

/// Operations whose answer depends on every file in the inventory, because a new caller can
/// appear in any file (architecture, "Forward and reverse questions").
pub(crate) fn reverse_dependent(method: Operation) -> bool {
    matches!(
        method,
        Operation::Impact
            | Operation::Changes
            | Operation::Expand
            | Operation::Neighborhood
            | Operation::Traverse
            | Operation::Path
    )
}

fn completeness_part(
    result: &Value,
    method: Operation,
    freshness: &Value,
    coverage: &Value,
    by_tier: &BTreeMap<String, u64>,
) -> Value {
    if matches!(method, Operation::Status | Operation::DbStatus) {
        return json!({"level": "not_applicable"});
    }
    let ranked = matches!(method, Operation::Recall | Operation::Search)
        || (method == Operation::Architecture
            && result.get("view").and_then(Value::as_str) != Some("changes"));
    let mut causes = Vec::<&'static str>::new();
    // No certificate exists yet, so nothing may say `exact`.
    causes.push("no_certificate");
    let mut inventory_basis = Value::Null;
    if reverse_dependent(method) {
        // The read-only inventory check (02.12) lifts the cause only when nothing differs.
        let check = result.get("inventoryCheck");
        let (unverified, extra) = crate::inventory_check::causes(check);
        if unverified {
            causes.push("inventory_unverified");
        }
        if let Some(extra) = extra {
            causes.push(extra);
        }
        if let Some(check) = check {
            inventory_basis = json!({
                "inventory": check.get("inventory").cloned().unwrap_or(Value::Null),
                "stalePaths": check.get("stalePaths").cloned().unwrap_or(Value::Null),
            });
        }
    }
    match freshness.get("state").and_then(Value::as_str) {
        Some("stale") => causes.push("stale_sources"),
        Some("unverified") => causes.push("freshness_unverified"),
        Some("unknown") => causes.push("freshness_unknown"),
        _ => {}
    }
    if coverage.get("known").and_then(Value::as_bool) != Some(true) {
        causes.push("coverage_unknown");
    } else if coverage.get("complete").and_then(Value::as_bool) == Some(false) {
        causes.push("generation_partial");
    }
    if result.get("truncated").and_then(Value::as_bool) == Some(true)
        || result.get("state").and_then(Value::as_str) == Some("partial")
        || result
            .get("omissions")
            .and_then(Value::as_array)
            .is_some_and(|omissions| !omissions.is_empty())
    {
        causes.push("answer_truncated");
    }
    if by_tier.get("UNRESOLVED").copied().unwrap_or(0) > 0 {
        causes.push("unresolved_references");
    }
    if result.get("stagedRepair").is_some() {
        causes.push("generation_pending");
    }
    let level = if ranked { "ranked" } else { "lower_bound" };
    json!({
        "level": level,
        "causes": causes,
        "certificate": Value::Null,
        "inventory": inventory_basis,
        "emptyResultIsProof": false,
    })
}
