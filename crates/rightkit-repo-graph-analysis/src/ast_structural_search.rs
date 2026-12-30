//! Port of `blueprint/src/graph/ast-structural-search.mjs`: bounded structural search over the
//! node and edge properties the parsers and compilers already produced (kind, label, name,
//! qualified name, path prefix, declaring type, relation). It is not a regex over source.
//!
//! Node labels, qualified names and declaring types live in `evidence[0]` in this crate, where
//! the legacy graph kept them on the node.

use serde_json::{json, Value};
use std::collections::HashSet;

use crate::graph::GraphGeneration;
use crate::model::GraphNode;

const DEFAULT_LIMIT: u64 = 50;
const MAX_LIMIT: u64 = 200;

fn safe_limit(value: Option<u64>) -> usize {
    match value {
        Some(parsed) if parsed > 0 => parsed.min(MAX_LIMIT) as usize,
        _ => DEFAULT_LIMIT as usize,
    }
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        Value::Bool(false) => None,
        other => Some(other.to_string()),
    }
}

fn pattern_text(pattern: &Value, key: &str) -> Option<String> {
    pattern
        .get(key)
        .and_then(text_of)
        .filter(|text| !text.is_empty())
}

fn node_labels(node: &GraphNode) -> Vec<&str> {
    node.evidence
        .first()
        .and_then(|evidence| evidence.get("labels"))
        .and_then(Value::as_array)
        .map(|labels| labels.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn evidence_text<'a>(node: &'a GraphNode, key: &str) -> Option<&'a str> {
    node.evidence
        .first()
        .and_then(|evidence| evidence.get(key))
        .and_then(Value::as_str)
}

fn kind_matches(node: &GraphNode, kind: Option<&str>) -> bool {
    let Some(kind) = kind else { return true };
    let wanted = kind.to_lowercase();
    node.kind.to_lowercase() == wanted
        || node_labels(node)
            .iter()
            .any(|label| label.to_lowercase() == wanted)
}

fn name_matches(node: &GraphNode, name: Option<&str>, exact: bool) -> bool {
    let Some(name) = name else { return true };
    let values: Vec<&str> = [node.name.as_deref(), evidence_text(node, "qualifiedName")]
        .into_iter()
        .flatten()
        .filter(|value| !value.is_empty())
        .collect();
    if exact {
        return values.contains(&name);
    }
    let wanted = name.to_lowercase();
    values
        .iter()
        .any(|value| value.to_lowercase().contains(&wanted))
}

fn node_order(node: &GraphNode) -> (String, String, String) {
    (
        node.path.clone().unwrap_or_default(),
        evidence_text(node, "qualifiedName")
            .map(str::to_owned)
            .or_else(|| node.name.clone().filter(|name| !name.is_empty()))
            .unwrap_or_else(|| node.id.clone()),
        node.id.clone(),
    )
}

/// Structural search over a generation. `pattern` may carry `kind`, `label`, `name`,
/// `exactName`, `pathPrefix`, `declaringType`, `relation` and `limit`; `limit` is the caller's
/// fallback when the pattern names none. At most 200 nodes (50 by default) and four times as
/// many edges touching them come back, in a fixed order, and a cut is reported as
/// `structural_search_limit`.
pub fn search_ast_structure(
    generation: &GraphGeneration,
    pattern: &Value,
    limit: Option<u64>,
) -> Value {
    let limit = safe_limit(pattern.get("limit").and_then(Value::as_u64).or(limit));
    let kind = pattern_text(pattern, "kind");
    let name = pattern_text(pattern, "name");
    let exact = pattern.get("exactName").and_then(Value::as_bool) == Some(true);
    let path_prefix = pattern_text(pattern, "pathPrefix").map(|value| value.replace('\\', "/"));
    let relation = pattern_text(pattern, "relation");
    let declaring_type = pattern_text(pattern, "declaringType");
    let label = pattern_text(pattern, "label");

    let mut nodes: Vec<&GraphNode> = generation
        .nodes
        .iter()
        .filter(|node| kind_matches(node, kind.as_deref()))
        .filter(|node| name_matches(node, name.as_deref(), exact))
        .filter(|node| {
            path_prefix.as_deref().is_none_or(|prefix| {
                node.path
                    .as_deref()
                    .unwrap_or("")
                    .replace('\\', "/")
                    .starts_with(prefix)
            })
        })
        .filter(|node| {
            declaring_type.as_deref().is_none_or(|wanted| {
                evidence_text(node, "declaringType") == Some(wanted)
                    || evidence_text(node, "qualifiedName")
                        .unwrap_or("")
                        .starts_with(&format!("{wanted}."))
            })
        })
        .filter(|node| {
            label
                .as_deref()
                .is_none_or(|wanted| node_labels(node).contains(&wanted))
        })
        .collect();
    nodes.sort_by_key(|node| node_order(node));
    let total = nodes.len();
    nodes.truncate(limit);
    let selected_ids: HashSet<&str> = nodes.iter().map(|node| node.id.as_str()).collect();
    let mut edges: Vec<&crate::model::GraphEdge> = generation
        .edges
        .iter()
        .filter(|edge| relation.as_deref().is_none_or(|wanted| edge.kind == wanted))
        .filter(|edge| {
            selected_ids.contains(edge.source.as_str())
                || edge
                    .target
                    .as_deref()
                    .is_some_and(|target| selected_ids.contains(target))
        })
        .collect();
    edges.sort_by(|left, right| left.id.cmp(&right.id));
    let edges_total = edges.len();
    edges.truncate(limit * 4);
    let node_cut = total - nodes.len();
    let edge_cut = edges_total - edges.len();
    let truncated = node_cut > 0 || edge_cut > 0;
    let mut omissions = Vec::new();
    if node_cut > 0 {
        omissions.push(json!({"reason": "structural_search_limit", "scope": "nodes", "limit": limit, "omitted": node_cut}));
    }
    if edge_cut > 0 {
        omissions.push(json!({"reason": "structural_search_limit", "scope": "edges", "limit": limit * 4, "omitted": edge_cut}));
    }
    json!({
        "schemaVersion": 1,
        "kind": "ast-structural-search",
        "generationId": generation.generation_id,
        "pattern": pattern,
        "nodes": nodes,
        "edges": edges,
        "truncated": truncated,
        "omissions": omissions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generation_with_fan_out(targets: usize) -> GraphGeneration {
        let nodes = vec![json!({"id": "n1", "kind": "symbol", "name": "f", "generationId": "g"})];
        let edges: Vec<Value> = (0..targets)
            .map(|i| {
                json!({"id": format!("e{i:02}"), "kind": "calls", "source": "n1",
                       "target": format!("t{i:02}"), "generationId": "g"})
            })
            .collect();
        serde_json::from_value(json!({
            "schema_version": 1, "provider": "test", "provider_version": "1", "generation_id": "g",
            "source_hash": "h", "repo_root": "/", "complete": true, "nodes": nodes, "edges": edges,
            "files": [], "truncation_reasons": [],
        }))
        .expect("generation fixture")
    }

    #[test]
    fn edges_cut_at_the_bound_are_reported_with_their_count() {
        let generation = generation_with_fan_out(10);
        let answer = search_ast_structure(&generation, &json!({"limit": 1}), None);
        assert_eq!(answer["edges"].as_array().map(Vec::len), Some(4));
        assert_eq!(answer["truncated"], json!(true));
        assert_eq!(
            answer["omissions"],
            json!([{"reason": "structural_search_limit", "scope": "edges", "limit": 4, "omitted": 6}])
        );
    }

    #[test]
    fn an_answer_within_the_bound_reports_no_omission() {
        let generation = generation_with_fan_out(3);
        let answer = search_ast_structure(&generation, &json!({"limit": 1}), None);
        assert_eq!(answer["edges"].as_array().map(Vec::len), Some(3));
        assert_eq!(answer["truncated"], json!(false));
        assert_eq!(answer["omissions"], json!([]));
    }
}
