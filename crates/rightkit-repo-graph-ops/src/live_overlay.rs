//! Native port of `blueprint/src/sources/live-overlay.mjs`, and the overlay a query carries.
//!
//! Files whose working-tree content has moved past the published generation: a file the
//! generation recorded whose content digest now differs, or a file the generation never recorded
//! that is newer than the moment the generation was sealed. Complementary to
//! [`crate::dirty_files`] (git status, tracked-status aware): this reads drift against the
//! generation itself, so it also finds changes git does not report. The walk is the graph's own
//! digest scan, so the ignore rules and the supported-file universe are the index's.

use crate::api::CancellationToken;
use crate::dirty_files::{
    is_overlay_path, make_candidate, safe_relative, xxh3_hex, CandidateBody, CandidateSource,
    DEFAULT_DIFF_BYTE_CAP, DEFAULT_MAX_OVERLAY,
};
use crate::graph::{self, GraphGeneration};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub const ADAPTER_ID: &str = "membrane-sources/live-overlay";
pub const ADAPTER_LAYER: u8 = 1;
pub const DEFAULT_BODY_BYTE_CAP: usize = 2000;
const MAX_BODY_FILE_BYTES: u64 = 2 * 1024 * 1024;
const TRUNCATION_MARKER: &str = "\n\n[…file body truncated; per-file byte cap applied…]";

/// What the generation recorded: the content digest of each indexed path and the moment it was
/// sealed (`sealedAtUnixMs` of its source observation).
#[derive(Debug, Clone, Default)]
pub struct GenerationMeta {
    pub indexed_at_ms: Option<u64>,
    pub recorded_hashes: HashMap<String, String>,
}

fn strip_digest(value: &str) -> &str {
    value.strip_prefix("xxh128:").unwrap_or(value)
}

/// The recorded hashes of `generation` (the first evidence entry of each node that names a path
/// and a content hash) and its seal time.
pub fn generation_meta(
    generation: &GraphGeneration,
    source_observation: Option<&Value>,
) -> GenerationMeta {
    let mut recorded_hashes = HashMap::new();
    for node in &generation.nodes {
        let Some(evidence) = node.evidence.first() else {
            continue;
        };
        if let (Some(path), Some(hash)) = (
            evidence.get("path").and_then(Value::as_str),
            evidence.get("contentHash").and_then(Value::as_str),
        ) {
            recorded_hashes.insert(path.to_owned(), hash.to_owned());
        }
    }
    GenerationMeta {
        indexed_at_ms: source_observation
            .and_then(|value| value.get("sealedAtUnixMs"))
            .and_then(Value::as_u64),
        recorded_hashes,
    }
}

struct Body {
    text: String,
    lines: usize,
    body_hash: String,
}

fn read_body(absolute: &Path, byte_cap: usize) -> Option<Body> {
    let metadata = std::fs::metadata(absolute).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_BODY_FILE_BYTES {
        return None;
    }
    let raw = std::fs::read(absolute).ok()?;
    let body = String::from_utf8_lossy(&raw).into_owned();
    let text = if body.chars().count() > byte_cap {
        let mut cut: String = body.chars().take(byte_cap).collect();
        cut.push_str(TRUNCATION_MARKER);
        cut
    } else {
        body
    };
    let lines = text.split('\n').count();
    let body_hash = xxh3_hex(&text);
    Some(Body {
        text,
        lines,
        body_hash,
    })
}

fn modified_ms(absolute: &Path) -> Option<u128> {
    std::fs::metadata(absolute)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|elapsed| elapsed.as_millis())
}

/// The live-overlay adapter: candidates, omissions, `scannedCount` and `surfacedCount`. Without
/// recorded hashes and a seal time it cannot establish drift and answers `graph_unavailable`.
pub fn produce(
    root: &Path,
    meta: &GenerationMeta,
    body_byte_cap: usize,
    max_overlay: usize,
    cancellation: &CancellationToken,
) -> Value {
    if meta.recorded_hashes.is_empty() && meta.indexed_at_ms.is_none() {
        return json!({"candidates": [], "omissions": [
            {"id": format!("{ADAPTER_ID}:graph"), "layer": ADAPTER_LAYER, "reason": "graph_unavailable"}
        ]});
    }
    let scan = match graph::scan_repository_digests_with_cancellation(
        root,
        &graph::ScanOptions::default(),
        cancellation,
    ) {
        Ok(scan) => scan,
        Err(error) => {
            let reason = match error {
                graph::GraphError::Cancelled => "overlay_scan_cancelled",
                _ => "overlay_scan_failed",
            };
            return json!({"candidates": [], "omissions": [
                {"id": format!("{ADAPTER_ID}:scan"), "layer": ADAPTER_LAYER, "reason": reason}
            ]});
        }
    };
    let mut candidates = Vec::new();
    let mut omissions = Vec::new();
    let mut scanned = 0usize;
    let mut surfaced = 0usize;
    for file in &scan.files {
        if surfaced >= max_overlay {
            break;
        }
        let Some(safe) = safe_relative(&file.path) else {
            omissions.push(json!({"id": format!("{ADAPTER_ID}:{}", file.path),
                "layer": ADAPTER_LAYER, "reason": "overlay_outside_scope"}));
            continue;
        };
        if !is_overlay_path(&safe) {
            continue;
        }
        scanned += 1;
        let absolute = root.join(&safe);
        let recorded = meta.recorded_hashes.get(&safe);
        match recorded {
            Some(hash) => {
                if strip_digest(hash) == strip_digest(&file.content_hash) {
                    continue;
                }
            }
            None => {
                let Some(sealed) = meta.indexed_at_ms else {
                    continue;
                };
                match modified_ms(&absolute) {
                    Some(modified) if modified > u128::from(sealed) => {}
                    _ => continue,
                }
            }
        }
        let Some(body) = read_body(&absolute, body_byte_cap) else {
            continue;
        };
        surfaced += 1;
        let overlay = if recorded.is_some() { 1.0 } else { 0.85 };
        candidates.push(make_candidate(
            CandidateSource {
                adapter: ADAPTER_ID,
                layer: ADAPTER_LAYER,
                source_kind: "live_overlay",
                source_path: &safe,
                resolver: &format!("blueprint graph overlay --check {safe}"),
            },
            if recorded.is_some() { 0.9 } else { 0.85 },
            json!({"overlay": overlay, "freshness": 1.0}),
            CandidateBody {
                text: &body.text,
                start_line: 1,
                end_line: body.lines,
                body_hash: &body.body_hash,
                estimated_tokens: body.lines,
            },
        ));
    }
    json!({"candidates": candidates, "omissions": omissions,
        "scannedCount": scanned, "surfacedCount": surfaced})
}

/// Both adapters over one repository, dirty files first; a live candidate for a path a dirty
/// candidate already covers is dropped (the planner's per-file dedupe).
pub fn overlay(
    root: &Path,
    generation: &GraphGeneration,
    source_observation: Option<&Value>,
    include_live: bool,
    cancellation: &CancellationToken,
) -> Value {
    let dirty = crate::dirty_files::produce(root, DEFAULT_DIFF_BYTE_CAP, DEFAULT_MAX_OVERLAY);
    let live = if include_live {
        produce(
            root,
            &generation_meta(generation, source_observation),
            DEFAULT_BODY_BYTE_CAP,
            DEFAULT_MAX_OVERLAY,
            cancellation,
        )
    } else {
        json!({"candidates": [], "omissions": []})
    };
    let listed = |value: &Value, key: &str| -> Vec<Value> {
        value
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let dirty_candidates = listed(&dirty, "candidates");
    let covered: HashSet<String> = dirty_candidates
        .iter()
        .filter_map(|candidate| candidate.get("id").and_then(Value::as_str))
        .filter_map(|id| id.strip_prefix(&format!("{}:", crate::dirty_files::ADAPTER_ID)))
        .map(str::to_owned)
        .collect();
    let mut candidates = dirty_candidates;
    let mut live_kept = 0usize;
    for candidate in listed(&live, "candidates") {
        let path = candidate
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| id.strip_prefix(&format!("{ADAPTER_ID}:")))
            .unwrap_or_default();
        if covered.contains(path) {
            continue;
        }
        live_kept += 1;
        candidates.push(candidate);
    }
    let mut omissions = listed(&dirty, "omissions");
    omissions.extend(listed(&live, "omissions"));
    json!({
        "schemaVersion": 1,
        "kind": "workspace_overlay",
        "state": if candidates.is_empty() { "clean" } else { "overlay" },
        "candidateCount": candidates.len(),
        "dirtyCount": candidates.len() - live_kept,
        "liveCount": live_kept,
        "scannedCount": live.get("scannedCount").cloned().unwrap_or(Value::Null),
        "candidates": candidates,
        "omissions": omissions,
    })
}

const QUERY_DIFF_BYTE_CAP: usize = 1500;
const QUERY_MAX_OVERLAY: usize = 8;

/// The overlay a stale query answer carries: the dirty-files candidates only (a bounded
/// `git status` and per-file diffs), small enough to ride inside a query's byte bound.
pub fn query_overlay(root: &Path) -> Value {
    let dirty = crate::dirty_files::produce(root, QUERY_DIFF_BYTE_CAP, QUERY_MAX_OVERLAY);
    let candidates = dirty
        .get("candidates")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let count = candidates.as_array().map_or(0, Vec::len);
    json!({
        "schemaVersion": 1,
        "kind": "workspace_overlay",
        "state": if count == 0 { "clean" } else { "overlay" },
        "candidateCount": count,
        "candidates": candidates,
        "omissions": dirty.get("omissions").cloned().unwrap_or_else(|| json!([])),
    })
}
