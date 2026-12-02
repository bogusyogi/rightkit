//! `hygiene status` and `hygiene refresh` of the legacy `blueprint.mjs`: the graph-owned half.
//!
//! Hygiene facts are the output of an Audit fact collector (dead code, duplication, outdated
//! packages, debt markers, decomposition candidates and the like). Running that collector is
//! host-owned; this module binds its facts to a generation. `refresh` takes the collector's
//! facts, enriches the decomposition candidates with graph metrics (symbols, relationships; or
//! `unavailable` with the reason, never invented zeros), orders the checks as selected, writes
//! `facts.json` and a `manifest.json` bound to the generation, and `status` says whether that
//! manifest still describes the current graph.

use crate::api::BlueprintError;
use crate::graph::GraphGeneration;
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

pub const DEFAULT_HYGIENE_CHECKS: [&str; 9] = [
    "decomposition",
    "dead_code",
    "duplication",
    "outdated",
    "cargo_outdated",
    "binary_pins",
    "debt_markers",
    "dep_pinning",
    "negative_space",
];
pub const NETWORK_ONLY_HYGIENE_CHECKS: [&str; 2] = ["outdated", "cargo_outdated"];

/// The directory holding a repository's hygiene manifest and facts.
pub fn hygiene_dir(root: &Path) -> PathBuf {
    crate::graph_dir::repo_state_dir(root).join("hygiene")
}

fn graph_identity(root: &Path) -> (String, Option<String>) {
    match crate::cli::status(root.to_string_lossy().into_owned(), None) {
        Ok(status) => (
            status
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unavailable")
                .to_owned(),
            status
                .get("generationId")
                .and_then(Value::as_str)
                .map(str::to_owned),
        ),
        Err(_) => ("unavailable".to_owned(), None),
    }
}

/// The hygiene state: `missing` with no manifest, `fresh` when the graph is fresh and the manifest
/// was sealed from its generation, else `stale`.
pub fn hygiene_status(root: &Path) -> Value {
    let dir = hygiene_dir(root);
    let manifest_path = dir.join("manifest.json");
    let manifest = crate::incremental_phase2::read_artifact(&manifest_path);
    let facts = crate::incremental_phase2::read_artifact(&dir.join("facts.json"));
    let (Some(manifest), Some(_)) = (manifest.value, facts.value) else {
        return json!({"schemaVersion": 1, "kind": "blueprint-hygiene", "state": "missing",
            "manifestPath": manifest_path.to_string_lossy()});
    };
    let (graph_state, generation_id) = graph_identity(root);
    let matches = generation_id.is_some()
        && manifest.get("sourceGenerationId").and_then(Value::as_str) == generation_id.as_deref();
    let mut answer = match manifest {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    answer.insert(
        "state".into(),
        json!(if graph_state == "fresh" && matches {
            "fresh"
        } else {
            "stale"
        }),
    );
    answer.insert("graphState".into(), json!(graph_state));
    answer.insert("generationMatches".into(), json!(matches));
    Value::Object(answer)
}

fn extension(path: &str) -> String {
    path.rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_parsed(path: &str) -> bool {
    let ext = extension(path);
    !ext.is_empty()
        && crate::lib_cli_languages::language_by_extension(&ext)
            .get("fallback")
            .and_then(Value::as_bool)
            == Some(false)
}

fn unavailability(paths: &[String], indexed: &HashSet<&str>) -> Option<String> {
    let unparsed: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|path| !is_parsed(path))
        .collect();
    if !unparsed.is_empty() {
        return Some(format!(
            "language not parsed by provider: {}",
            unparsed.join(", ")
        ));
    }
    let unindexed: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|path| !indexed.contains(path))
        .collect();
    (!unindexed.is_empty()).then(|| format!("not in graph generation: {}", unindexed.join(", ")))
}

fn enrich(
    candidate: &mut Value,
    paths: &[String],
    generation: &GraphGeneration,
    indexed: &HashSet<&str>,
) {
    let Some(object) = candidate.as_object_mut() else {
        return;
    };
    if let Some(reason) = unavailability(paths, indexed) {
        object.insert("graphMetrics".into(), json!("unavailable"));
        object.insert("graphMetricsReason".into(), json!(reason));
        return;
    }
    let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let symbols: Vec<&crate::model::GraphNode> = generation
        .nodes
        .iter()
        .filter(|node| {
            node.path
                .as_deref()
                .is_some_and(|path| wanted.contains(path))
                && (node.kind == "symbol" || node.kind == "class")
        })
        .collect();
    let symbol_ids: HashSet<&str> = symbols.iter().map(|node| node.id.as_str()).collect();
    let mut spans: Vec<(i64, String, Value)> = symbols
        .iter()
        .map(|node| {
            let evidence = node.evidence.first();
            let start = evidence
                .and_then(|entry| entry.get("startLine"))
                .and_then(Value::as_i64);
            let end = evidence
                .and_then(|entry| entry.get("endLine"))
                .and_then(Value::as_i64);
            let lines = match (start, end) {
                (Some(start), Some(end)) if start != 0 && end != 0 => end - start + 1,
                _ => 0,
            };
            let name = evidence
                .and_then(|entry| entry.get("qualifiedName"))
                .and_then(Value::as_str)
                .or(node.name.as_deref())
                .unwrap_or_default()
                .to_owned();
            let labels = evidence
                .and_then(|entry| entry.get("labels"))
                .cloned()
                .unwrap_or_else(|| json!([]));
            (
                lines,
                name.clone(),
                json!({"name": name, "kind": node.kind, "path": node.path, "labels": labels,
                    "startLine": start, "endLine": end, "lines": lines}),
            )
        })
        .collect();
    spans.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let incoming = generation
        .edges
        .iter()
        .filter(|edge| {
            edge.target
                .as_deref()
                .is_some_and(|target| symbol_ids.contains(target))
                && !symbol_ids.contains(edge.source.as_str())
        })
        .count();
    let outgoing = generation
        .edges
        .iter()
        .filter(|edge| {
            symbol_ids.contains(edge.source.as_str())
                && !edge
                    .target
                    .as_deref()
                    .is_some_and(|target| symbol_ids.contains(target))
        })
        .count();
    object.insert("graphMetrics".into(), json!("available"));
    object.insert("symbolCount".into(), json!(symbols.len()));
    object.insert(
        "largestSymbolLines".into(),
        json!(spans.first().map_or(0, |span| span.0)),
    );
    object.insert("incomingRelationships".into(), json!(incoming));
    object.insert("outgoingRelationships".into(), json!(outgoing));
    object.insert(
        "topSymbols".into(),
        Value::Array(spans.into_iter().take(12).map(|span| span.2).collect()),
    );
}

/// Add graph metrics to the decomposition candidates of `facts` (`oversized` by `file`,
/// `mechanical_splits` by `part_files` or `files`) and publish them as `facts.decomposition`.
pub fn enrich_decomposition_candidates(facts: &mut Value, generation: &GraphGeneration) {
    let indexed: HashSet<&str> = generation
        .nodes
        .iter()
        .filter_map(|node| node.path.as_deref())
        .collect();
    let Some(check) = facts
        .get_mut("checks")
        .and_then(Value::as_array_mut)
        .and_then(|checks| {
            checks
                .iter_mut()
                .find(|check| check.get("check").and_then(Value::as_str) == Some("decomposition"))
        })
    else {
        return;
    };
    let Some(meta) = check.get_mut("meta").filter(|meta| meta.is_object()) else {
        return;
    };
    if let Some(candidates) = meta.get_mut("oversized").and_then(Value::as_array_mut) {
        for candidate in candidates {
            let file = candidate
                .get("file")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .into_iter()
                .collect::<Vec<_>>();
            enrich(candidate, &file, generation, &indexed);
        }
    }
    if let Some(candidates) = meta
        .get_mut("mechanical_splits")
        .and_then(Value::as_array_mut)
    {
        for candidate in candidates {
            let parts = candidate
                .get("part_files")
                .or_else(|| candidate.get("files"))
                .and_then(Value::as_array)
                .map(|files| {
                    files
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            enrich(candidate, &parts, generation, &indexed);
        }
    }
    let mut review: Vec<Value> = Vec::new();
    for key in ["oversized", "mechanical_splits"] {
        if let Some(items) = meta.get(key).and_then(Value::as_array) {
            review.extend(items.iter().cloned());
        }
    }
    meta["graphMetricsVersion"] = json!(2);
    meta["review_candidates"] = Value::Array(review);
    let decomposition = meta.clone();
    facts["decomposition"] = decomposition;
}

/// Seal a hygiene refresh from collector `facts`. `only` selects checks (comma-list order is
/// kept; default [`DEFAULT_HYGIENE_CHECKS`]); `offline` records the network-only checks as skipped.
/// Without `facts` the answer is `unavailable` (`audit_collector_missing`), as when the legacy
/// collector script was absent. A graph that is not fresh answers `stale` or `missing` and writes
/// nothing.
pub fn hygiene_refresh(
    root: &Path,
    facts: Option<Value>,
    only: Option<&[String]>,
    offline: bool,
) -> Result<Value, BlueprintError> {
    let (graph_state, generation_id) = graph_identity(root);
    if graph_state != "fresh" {
        return Ok(json!({
            "schemaVersion": 1, "kind": "blueprint-hygiene",
            "state": if graph_state == "missing" { "missing" } else { "stale" },
            "graphState": graph_state,
            "error": "fresh Blueprint graph required before hygiene refresh",
        }));
    }
    let selected: Vec<String> = match only {
        Some(list) => list
            .iter()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .collect(),
        None => DEFAULT_HYGIENE_CHECKS
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
    };
    if selected.is_empty()
        || selected.iter().any(|value| {
            value.is_empty()
                || !value
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
    {
        return Err(BlueprintError::invalid(
            "hygiene only must be a comma-separated list of check identifiers",
        ));
    }
    let collector_checks: Vec<&String> = selected
        .iter()
        .filter(|check| !(offline && NETWORK_ONLY_HYGIENE_CHECKS.contains(&check.as_str())))
        .collect();
    let Some(mut facts) = facts else {
        if collector_checks.is_empty() {
            return seal(
                root,
                json!({"kind": "audit-facts", "generated_at": crate::iso_time::iso_now(),
                "workspace": root.to_string_lossy(), "checks": []}),
                &selected,
                offline,
                generation_id,
            );
        }
        return Ok(
            json!({"schemaVersion": 1, "kind": "blueprint-hygiene", "state": "unavailable",
            "reasonCode": "audit_collector_missing"}),
        );
    };
    if !facts.get("checks").is_some_and(Value::is_array) {
        return Err(BlueprintError::invalid(
            "hygiene facts carry no checks array",
        ));
    }
    let db_path = crate::graph_dir::graph_db_path(root);
    if let Ok((generation, _)) = crate::engine::load_current_shared(&db_path) {
        enrich_decomposition_candidates(&mut facts, &generation);
    }
    seal(root, facts, &selected, offline, generation_id)
}

fn seal(
    root: &Path,
    mut facts: Value,
    selected: &[String],
    offline: bool,
    generation_id: Option<String>,
) -> Result<Value, BlueprintError> {
    let mut checks: Vec<Value> = facts
        .get("checks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if offline {
        for check in selected
            .iter()
            .filter(|check| NETWORK_ONLY_HYGIENE_CHECKS.contains(&check.as_str()))
        {
            checks.push(json!({
                "check": check,
                "tool": if check == "outdated" { "package-manager outdated" } else { "cargo-outdated" },
                "required": false, "command": null, "exit_code": null, "status": "skipped",
                "skip_reason": "offline mode", "findings_count": null, "duration_ms": 0,
                "meta": null, "log": "", "tool_absent": false,
            }));
        }
    }
    let position = |check: &Value| {
        check
            .get("check")
            .and_then(Value::as_str)
            .and_then(|name| selected.iter().position(|value| value == name))
            .unwrap_or(usize::MAX)
    };
    checks.sort_by_key(position);
    facts["checks"] = Value::Array(checks.clone());
    let dir = hygiene_dir(root);
    let facts_path = dir.join("facts.json");
    crate::incremental_phase2::write_json_atomic(&facts_path, &facts)?;
    let chosen: BTreeSet<&String> = selected.iter().collect();
    let sealed: Vec<Value> = checks
        .into_iter()
        .filter(|check| {
            check
                .get("check")
                .and_then(Value::as_str)
                .is_some_and(|name| chosen.iter().any(|value| value.as_str() == name))
        })
        .collect();
    let db_path = crate::graph_dir::graph_db_path(root);
    let (source_hash, provider) =
        match crate::store::open_store_read_only(&db_path)
            .ok()
            .and_then(|connection| {
                crate::store::read_generation_envelope(&connection)
                    .ok()
                    .flatten()
            }) {
            Some(envelope) => (
                envelope
                    .manifest
                    .as_ref()
                    .and_then(|manifest| manifest.get("sourceHash"))
                    .cloned()
                    .unwrap_or(Value::Null),
                envelope.provider.unwrap_or(Value::Null),
            ),
            None => (Value::Null, Value::Null),
        };
    let manifest = json!({
        "schemaVersion": 1, "kind": "blueprint-hygiene", "state": "fresh",
        "sourceGenerationId": generation_id, "sourceHash": source_hash, "provider": provider,
        "refreshedAt": facts.get("generated_at"), "selectedChecks": selected,
        "factsPath": facts_path.to_string_lossy(), "checks": sealed,
    });
    crate::incremental_phase2::write_json_atomic(&dir.join("manifest.json"), &manifest)?;
    Ok(manifest)
}
