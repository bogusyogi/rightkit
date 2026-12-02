//! Native port of `blueprint/src/graph/neighborhood.mjs`.
//!
//! The bounded local subgraph around a set of anchors: a breadth-first walk of at most
//! `local_radius` hops (directional kinds forward only, every other kind both ways, unresolved
//! edges never followed), then a token-budgeted selection of the nodes within `max_hops`,
//! best evidence tier first. Answers `RepositoryNeighborhoodV1`.

use crate::api::BlueprintError;
use crate::graph::GraphGeneration;
use crate::model::{GraphEdge, GraphNode};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

pub const MAX_HOPS: usize = 2;
pub const DEFAULT_BUDGET_TOKENS: f64 = 8000.0;
pub const DIRECTIONAL_KINDS: [&str; 4] = ["IMPORTS", "CALLS", "TESTS", "CONFIGURES"];
pub const UNDIRECTIONAL_KINDS: [&str; 4] = ["CONTAINS", "REFERENCES", "DEFINES", "DOCS_LINK"];

/// Options of [`build_neighborhood`]; `local_radius` defaults to `max_hops + 1`.
#[derive(Debug, Clone)]
pub struct NeighborhoodOptions {
    pub budget_tokens: f64,
    pub receipt_id: Option<String>,
    pub repo_id: Option<String>,
    pub repo_root: Option<String>,
    pub max_hops: usize,
    pub local_radius: Option<usize>,
}

impl Default for NeighborhoodOptions {
    fn default() -> Self {
        Self {
            budget_tokens: DEFAULT_BUDGET_TOKENS,
            receipt_id: None,
            repo_id: None,
            repo_root: None,
            max_hops: MAX_HOPS,
            local_radius: None,
        }
    }
}

/// Evidence tier of an edge: the `confidenceTier` its first evidence entry that names one carries.
pub(crate) fn edge_tier(edge: &GraphEdge) -> Option<&str> {
    edge.evidence
        .iter()
        .find_map(|entry| entry.get("confidenceTier").and_then(Value::as_str))
}

/// True when the edge is marked unresolved (`resolved: false` in its evidence) or has no target.
pub(crate) fn edge_unresolved(edge: &GraphEdge) -> bool {
    edge.target.is_none()
        || edge
            .evidence
            .iter()
            .find_map(|entry| entry.get("resolved").and_then(Value::as_bool))
            == Some(false)
}

pub(crate) fn tier_rank(tier: Option<&str>) -> usize {
    match tier {
        Some("EXACT_RESOLUTION") => 0,
        Some("SAME_FILE_LEXICAL") => 1,
        Some("CROSS_FILE_HEURISTIC") => 2,
        Some("UNRESOLVED") => 3,
        _ => 4,
    }
}

/// Wire weight of an edge: an evidence-tier projection, never a ranking signal.
pub fn edge_weight(edge: &GraphEdge) -> f64 {
    if edge_unresolved(edge) {
        return 0.0;
    }
    match edge_tier(edge) {
        None => 0.5,
        Some("EXACT_RESOLUTION") => 1.0,
        Some("SAME_FILE_LEXICAL") => 0.75,
        Some("CROSS_FILE_HEURISTIC") => 0.5,
        Some("UNRESOLVED") => 0.0,
        Some(_) => 0.5,
    }
}

pub(crate) fn node_span(node: &GraphNode) -> (i64, i64) {
    let evidence = node.evidence.first();
    let start = evidence
        .and_then(|entry| entry.get("startLine"))
        .and_then(Value::as_i64)
        .unwrap_or(1);
    let end = evidence
        .and_then(|entry| entry.get("endLine"))
        .and_then(Value::as_i64)
        .unwrap_or(start);
    (start, end)
}

fn node_cost(node: &GraphNode) -> f64 {
    let (start, end) = node_span(node);
    let text = json!({"id": node.id, "name": node.name, "path": node.path, "span": [start, end]})
        .to_string();
    ((text.chars().count() as f64) / 4.0).ceil().max(1.0)
}

struct ResolvedAnchor<'a> {
    path: String,
    symbol: Option<String>,
    node: Option<&'a GraphNode>,
}

fn resolve_anchors<'a>(
    generation: &'a GraphGeneration,
    anchors: &[String],
) -> Vec<ResolvedAnchor<'a>> {
    let nodes = &generation.nodes;
    anchors
        .iter()
        .map(|value| {
            let exact = nodes
                .iter()
                .find(|node| node.id == *value)
                .or_else(|| {
                    nodes.iter().find(|node| {
                        node.path.as_deref() == Some(value.as_str()) && node.kind == "file"
                    })
                })
                .or_else(|| {
                    nodes
                        .iter()
                        .find(|node| node.path.as_deref() == Some(value.as_str()))
                });
            ResolvedAnchor {
                path: exact
                    .and_then(|node| node.path.clone())
                    .unwrap_or_else(|| value.clone()),
                symbol: exact.and_then(|node| {
                    if node.kind == "file" {
                        None
                    } else {
                        node.name.clone()
                    }
                }),
                node: exact,
            }
        })
        .collect()
}

/// Hop distances from the anchors over the local subgraph, in discovery order. A node outside
/// the radius is absent; an anchor is at 0. `local_radius` bounds the walk.
pub fn local_subgraph_hops(
    nodes: &[GraphNode],
    edges: &[GraphEdge],
    anchor_ids: &[String],
    local_radius: usize,
) -> (HashMap<String, usize>, Vec<String>) {
    let node_ids: HashSet<&str> = nodes.iter().map(|node| node.id.as_str()).collect();
    let mut outgoing: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut incoming: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in edges {
        if edge_unresolved(edge) {
            continue;
        }
        let Some(target) = edge.target.as_deref() else {
            continue;
        };
        if !node_ids.contains(edge.source.as_str()) || !node_ids.contains(target) {
            continue;
        }
        outgoing
            .entry(edge.source.as_str())
            .or_default()
            .push(target);
        if !DIRECTIONAL_KINDS.contains(&edge.kind.as_str()) {
            incoming
                .entry(target)
                .or_default()
                .push(edge.source.as_str());
        }
    }
    let mut distances: HashMap<String, usize> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for id in anchor_ids {
        if node_ids.contains(id.as_str()) && !distances.contains_key(id) {
            distances.insert(id.clone(), 0);
            order.push(id.clone());
        }
    }
    let mut frontier: Vec<String> = order.clone();
    let mut depth = 0usize;
    while !frontier.is_empty() && depth < local_radius {
        depth += 1;
        let mut next = Vec::new();
        for id in &frontier {
            let reach = outgoing
                .get(id.as_str())
                .into_iter()
                .flatten()
                .chain(incoming.get(id.as_str()).into_iter().flatten());
            for target in reach {
                if distances.contains_key(*target) {
                    continue;
                }
                distances.insert((*target).to_owned(), depth);
                order.push((*target).to_owned());
                next.push((*target).to_owned());
            }
        }
        frontier = next;
    }
    (distances, order)
}

/// Build the `RepositoryNeighborhoodV1` answer for `anchors` (node ids, file paths or symbol
/// paths) over `generation`.
pub fn build_neighborhood(
    generation: &GraphGeneration,
    anchors: &[String],
    options: &NeighborhoodOptions,
) -> Value {
    let max_hops = options.max_hops;
    let local_radius = options.local_radius.unwrap_or(max_hops + 1);
    let budget = options.budget_tokens;
    let all_nodes = &generation.nodes;
    let all_edges = &generation.edges;
    let by_id: HashMap<&str, &GraphNode> = all_nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let resolved = resolve_anchors(generation, anchors);
    let anchor_ids: Vec<String> = resolved
        .iter()
        .filter_map(|anchor| anchor.node.map(|node| node.id.clone()))
        .collect();
    let anchor_set: HashSet<&str> = anchor_ids.iter().map(String::as_str).collect();

    let (distances, local_order) =
        local_subgraph_hops(all_nodes, all_edges, &anchor_ids, local_radius);
    let local_nodes: Vec<&GraphNode> = local_order
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied())
        .collect();
    let local_edges: Vec<&GraphEdge> = all_edges
        .iter()
        .filter(|edge| {
            distances.contains_key(&edge.source)
                && edge
                    .target
                    .as_ref()
                    .is_some_and(|target| distances.contains_key(target))
        })
        .collect();
    let mut evidence_rank: HashMap<&str, usize> = HashMap::new();
    for edge in &local_edges {
        let rank = tier_rank(edge_tier(edge));
        for id in [Some(edge.source.as_str()), edge.target.as_deref()]
            .into_iter()
            .flatten()
        {
            let slot = evidence_rank.entry(id).or_insert(4);
            *slot = (*slot).min(rank);
        }
    }
    let rank_of = |id: &str| evidence_rank.get(id).copied().unwrap_or(4);
    let hops_of = |id: &str| distances.get(id).copied().unwrap_or(usize::MAX);

    let mut selected_order: Vec<String> = Vec::new();
    let mut selected: HashSet<String> = HashSet::new();
    let mut used = 0.0f64;
    for id in &anchor_ids {
        if let Some(node) = by_id.get(id.as_str()) {
            used += node_cost(node);
        }
        if selected.insert(id.clone()) {
            selected_order.push(id.clone());
        }
    }
    let mut ranked: Vec<&GraphNode> = local_nodes
        .iter()
        .copied()
        .filter(|node| !selected.contains(&node.id) && hops_of(&node.id) <= max_hops)
        .collect();
    ranked.sort_by(|left, right| {
        rank_of(&left.id)
            .cmp(&rank_of(&right.id))
            .then(hops_of(&left.id).cmp(&hops_of(&right.id)))
            .then(left.id.cmp(&right.id))
    });
    let mut budget_omissions = 0usize;
    for node in ranked {
        let cost = node_cost(node);
        if used + cost > budget {
            budget_omissions += 1;
            continue;
        }
        selected.insert(node.id.clone());
        selected_order.push(node.id.clone());
        used += cost;
    }
    let hop_omissions = local_nodes
        .iter()
        .filter(|node| {
            !selected.contains(&node.id)
                && !anchor_set.contains(node.id.as_str())
                && hops_of(&node.id) > max_hops
        })
        .count();
    let unresolved = all_edges
        .iter()
        .filter(|edge| edge_unresolved(edge))
        .count();

    let mut neuron_nodes: Vec<&GraphNode> = selected_order
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).copied())
        .collect();
    neuron_nodes.sort_by(|left, right| {
        let left_anchor = !anchor_set.contains(left.id.as_str());
        let right_anchor = !anchor_set.contains(right.id.as_str());
        left_anchor.cmp(&right_anchor).then_with(|| {
            if left_anchor {
                rank_of(&left.id)
                    .cmp(&rank_of(&right.id))
                    .then(hops_of(&left.id).cmp(&hops_of(&right.id)))
                    .then(left.id.cmp(&right.id))
            } else {
                std::cmp::Ordering::Equal
            }
        })
    });
    let neurons: Vec<Value> = neuron_nodes
        .iter()
        .map(|node| {
            let (start, end) = node_span(node);
            json!({
                "id": node.id, "kind": node.kind, "path": node.path,
                "span": [start, end], "evidenceTier": rank_of(&node.id),
            })
        })
        .collect();
    let mut synapse_edges: Vec<&GraphEdge> = local_edges
        .iter()
        .copied()
        .filter(|edge| {
            selected.contains(&edge.source)
                && edge
                    .target
                    .as_ref()
                    .is_some_and(|target| selected.contains(target))
        })
        .collect();
    synapse_edges.sort_by(|left, right| left.id.cmp(&right.id));
    let synapses: Vec<Value> = synapse_edges
        .iter()
        .map(|edge| {
            json!({
                "id": edge.id, "kind": edge.kind, "source": edge.source, "target": edge.target,
                "confidenceTier": edge_tier(edge), "weight": edge_weight(edge),
                "resolved": !edge_unresolved(edge),
            })
        })
        .collect();
    let mut omissions = Vec::new();
    if budget_omissions > 0 {
        omissions.push(json!({"reason": "budget", "count": budget_omissions,
            "recovery": "raise --budget-tokens | blueprint neighborhood <path>"}));
    }
    if hop_omissions > 0 {
        omissions.push(json!({"reason": "hops", "count": hop_omissions,
            "recovery": "blueprint neighborhood <path>"}));
    }
    if unresolved > 0 {
        omissions.push(json!({"reason": "unresolved", "count": unresolved,
            "recovery": "blueprint neighborhood <path>"}));
    }
    let selected_ids: Vec<&str> = neuron_nodes.iter().map(|node| node.id.as_str()).collect();
    let circuits = if selected_ids.is_empty() {
        json!([])
    } else {
        json!([{"name": "repository-neighborhood", "neuronIds": selected_ids}])
    };
    json!({
        "schemaVersion": 1,
        "kind": "RepositoryNeighborhoodV1",
        "repoId": options.repo_id,
        "repoRoot": options.repo_root.clone().unwrap_or_else(|| generation.repo_root.clone()),
        "generationId": generation.generation_id,
        "receiptId": options.receipt_id,
        "anchors": resolved.iter().map(|anchor| json!({
            "path": anchor.path, "symbol": anchor.symbol, "protected": true,
        })).collect::<Vec<_>>(),
        "neurons": neurons,
        "synapses": synapses,
        "circuits": circuits,
        "bounds": {"budgetTokens": budget, "usedTokens": used, "maxHops": max_hops, "localRadius": local_radius},
        "omissions": omissions,
    })
}

/// Anchors of a `neighborhood` request: `input.anchors` (strings), else one of `anchor`, `seed`,
/// `path`, `target`, `nodeId`.
pub fn request_anchors(input: &Value) -> Result<Vec<String>, BlueprintError> {
    if let Some(list) = input.get("anchors").and_then(Value::as_array) {
        let anchors: Vec<String> = list
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .filter(|value| !value.is_empty())
            .collect();
        if !anchors.is_empty() {
            return Ok(anchors);
        }
    }
    for key in ["anchor", "seed", "path", "target", "nodeId"] {
        if let Some(value) = input.get(key).and_then(Value::as_str) {
            if !value.is_empty() {
                return Ok(vec![value.to_owned()]);
            }
        }
    }
    Err(BlueprintError::missing("input.anchors"))
}

/// The `neighborhood` operation over a loaded generation.
pub fn execute(generation: &GraphGeneration, input: &Value) -> Result<Value, BlueprintError> {
    let anchors = request_anchors(input)?;
    let mut options = NeighborhoodOptions::default();
    if let Some(budget) = input.get("budgetTokens").and_then(Value::as_f64) {
        if budget.is_finite() && budget >= 0.0 {
            options.budget_tokens = budget;
        }
    }
    if let Some(hops) = input.get("maxHops").and_then(Value::as_u64) {
        options.max_hops = hops as usize;
    }
    options.local_radius = input
        .get("localRadius")
        .and_then(Value::as_u64)
        .map(|radius| radius as usize);
    options.repo_id = input
        .get("repoId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(build_neighborhood(generation, &anchors, &options))
}
