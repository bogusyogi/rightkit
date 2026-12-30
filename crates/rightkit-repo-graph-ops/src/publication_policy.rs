//! Native port of `blueprint/src/graph/publication-policy.mjs`.
//!
//! The store publishes a generation in one SQLite transaction, so it never tears. This policy
//! answers the separate question (INV-014): is a candidate generation complete enough to
//! supersede the last complete one at all? Generations are the JSON documents the store holds
//! (`manifest`, `nodes`, `edges`).

use crate::api::BlueprintError;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};

fn normalize_path(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.replace('\\', "/"),
        Some(other) => other.to_string().replace('\\', "/"),
    }
}

fn id_key(value: &Value) -> String {
    match value.get("id") {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => "undefined".to_string(),
    }
}

fn own_path(value: &Value) -> Option<&Value> {
    value
        .get("path")
        .filter(|path| !path.is_null())
        .or_else(|| {
            value
                .get("evidence")
                .and_then(|evidence| evidence.get(0))
                .and_then(|first| first.get("path"))
        })
}

fn fact_path(fact: &Value, nodes_by_id: &HashMap<String, &Value>) -> String {
    let direct = normalize_path(own_path(fact));
    if !direct.is_empty() {
        return direct;
    }
    match fact.get("source") {
        Some(source) if !source.is_null() => {
            let key = source
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| source.to_string());
            nodes_by_id
                .get(&key)
                .map(|node| normalize_path(own_path(node)))
                .unwrap_or_default()
        }
        _ => String::new(),
    }
}

fn count_mismatch(counts: &Value, key: &str, actual: usize) -> bool {
    match counts.get(key) {
        None => false,
        Some(value) => !value
            .as_f64()
            .is_some_and(|number| number.fract() == 0.0 && number == actual as f64),
    }
}

fn flag(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool) == Some(true)
}

fn completeness_problems(generation: &Value) -> Vec<String> {
    let (Some(nodes), Some(edges)) = (
        generation.get("nodes").and_then(Value::as_array),
        generation.get("edges").and_then(Value::as_array),
    ) else {
        return vec!["generation_shape_invalid".to_string()];
    };
    let mut problems = Vec::new();
    let manifest = generation.get("manifest").unwrap_or(&Value::Null);
    if !flag(manifest.get("complete")) {
        problems.push("manifest_not_complete".to_string());
    }
    if flag(generation.get("truncated")) || flag(manifest.get("truncated")) {
        problems.push("generation_truncated".to_string());
    }
    if flag(
        generation
            .get("docTruth")
            .and_then(|doc| doc.get("truncated")),
    ) {
        problems.push("doc_truth_truncated".to_string());
    }
    if flag(
        manifest
            .get("repo")
            .and_then(|repo| repo.get("traversalTruncated")),
    ) || flag(manifest.get("traversalTruncated"))
    {
        problems.push("source_traversal_truncated".to_string());
    }
    if let Some(counts) = manifest.get("counts").filter(|counts| !counts.is_null()) {
        if count_mismatch(counts, "nodes", nodes.len()) {
            problems.push("manifest_node_count_mismatch".to_string());
        }
        if count_mismatch(counts, "edges", edges.len()) {
            problems.push("manifest_edge_count_mismatch".to_string());
        }
    }
    problems
}

fn removed_facts_outside_changed_paths(
    prior: Option<&Value>,
    candidate: &Value,
    changed_paths: Option<&[String]>,
) -> Vec<Value> {
    let (Some(prior), Some(changed_paths)) = (prior, changed_paths) else {
        return Vec::new();
    };
    let (Some(candidate_nodes), Some(candidate_edges)) = (
        candidate.get("nodes").and_then(Value::as_array),
        candidate.get("edges").and_then(Value::as_array),
    ) else {
        return Vec::new();
    };
    let changed: BTreeSet<String> = changed_paths
        .iter()
        .map(|path| path.replace('\\', "/"))
        .collect();
    let empty = Vec::new();
    let prior_nodes = prior
        .get("nodes")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let prior_edges = prior
        .get("edges")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let prior_by_id: HashMap<String, &Value> = prior_nodes
        .iter()
        .map(|node| (id_key(node), node))
        .collect();
    let node_ids: BTreeSet<String> = candidate_nodes.iter().map(id_key).collect();
    let edge_ids: BTreeSet<String> = candidate_edges.iter().map(id_key).collect();
    let mut removed = Vec::new();
    for node in prior_nodes {
        if node_ids.contains(&id_key(node)) {
            continue;
        }
        let path = fact_path(node, &prior_by_id);
        if !changed.contains(&path) {
            removed.push(json!({"factKind": "node", "factId": node.get("id"), "path": path}));
        }
    }
    for edge in prior_edges {
        if edge_ids.contains(&id_key(edge)) {
            continue;
        }
        let path = fact_path(edge, &prior_by_id);
        if !changed.contains(&path) {
            removed.push(json!({"factKind": "edge", "factId": edge.get("id"), "path": path}));
        }
    }
    removed
}

/// `evaluatePublicationCandidate(generation, { priorGeneration, changedPaths })`: a
/// `BlueprintPublicationDecision` whose `action` is `allow` or `block`. `changed_paths` of
/// `None` is a full replacement; `Some(&[])` is an incremental operation that may remove no
/// prior fact.
pub fn evaluate_publication_candidate(
    generation: &Value,
    prior_generation: Option<&Value>,
    changed_paths: Option<&[String]>,
) -> Value {
    let mut problems = completeness_problems(generation);
    let unexpected_shrink =
        removed_facts_outside_changed_paths(prior_generation, generation, changed_paths);
    if !unexpected_shrink.is_empty() {
        problems.push("unexpected_unrelated_fact_shrink".to_string());
    }
    json!({
        "schemaVersion": 1,
        "kind": "BlueprintPublicationDecision",
        "action": if problems.is_empty() { "allow" } else { "block" },
        "reasonCode": problems.first().map(String::as_str).unwrap_or("complete_generation"),
        "generationId": generation
            .get("manifest")
            .and_then(|manifest| manifest.get("generationId"))
            .cloned()
            .unwrap_or(Value::Null),
        "problems": problems,
        "unexpectedShrink": unexpected_shrink,
    })
}

/// `assertPublicationCandidate`: the decision when it allows, otherwise `publication_incomplete`
/// with the decision as `details`.
pub fn assert_publication_candidate(
    generation: &Value,
    prior_generation: Option<&Value>,
    changed_paths: Option<&[String]>,
) -> Result<Value, BlueprintError> {
    let decision = evaluate_publication_candidate(generation, prior_generation, changed_paths);
    if decision.get("action").and_then(Value::as_str) == Some("block") {
        let listed = decision
            .get("problems")
            .and_then(Value::as_array)
            .map(|problems| {
                problems
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let mut error = BlueprintError::new(
            "publication_incomplete",
            format!("blueprint publication blocked: {listed}"),
        );
        error.details = Some(Box::new(decision));
        return Err(error);
    }
    Ok(decision)
}

/// `assertCompleteFileBatches`: refuses an explicit partial provider batch (`parsed` or
/// `fileReport` marked `truncated: true` or `complete: false`) before a file delta deletes rows.
pub fn assert_complete_file_batches(batches: &[Value], path: &str) -> Result<(), BlueprintError> {
    let partial = |value: Option<&Value>| {
        value.is_some_and(|section| {
            flag(section.get("truncated"))
                || section.get("complete").and_then(Value::as_bool) == Some(false)
        })
    };
    for batch in batches {
        if partial(batch.get("parsed")) || partial(batch.get("fileReport")) {
            let mut error = BlueprintError::new(
                "publication_incomplete",
                format!("blueprint publication blocked: partial_file_extraction:{path}"),
            );
            error.details = Some(Box::new(json!({
                "schemaVersion": 1,
                "kind": "BlueprintPublicationDecision",
                "action": "block",
                "reasonCode": "partial_file_extraction",
                "path": path,
                "provider": batch
                    .get("provider")
                    .and_then(|provider| provider.get("id"))
                    .cloned()
                    .unwrap_or(Value::Null),
                "problems": ["partial_file_extraction"],
            })));
            return Err(error);
        }
    }
    Ok(())
}
