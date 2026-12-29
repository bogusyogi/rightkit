//! Native port of `blueprint/src/graph/traverse-store.mjs`.
//!
//! Bounded, ranked graph retrieval with a generation-and-query-bound continuation cursor:
//! `neighbors`, `impact`, `path`, `architecture`, the tabular encoding and the Mermaid view. The
//! legacy module read indexed SQL rows; this one walks the loaded generation, so a walk is
//! bounded by `maxNodes` and `maxEdges` (a cut is an omission) instead of by the SQL frontier.

use crate::api::BlueprintError;
use crate::graph::GraphGeneration;
use crate::model::{GraphEdge, GraphNode};
use crate::neighborhood::{edge_tier, tier_rank};
use crate::traversal_cursor::{
    decode_traversal_cursor, encode_traversal_cursor, traversal_binding,
};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

pub const DEFAULT_BUDGET: usize = 2000;
pub const DEFAULT_MAX_NODES: usize = 5000;
pub const DEFAULT_MAX_EDGES: usize = 20_000;

/// Freshness fields every payload carries.
#[derive(Debug, Clone)]
pub struct TraversalFreshness {
    pub source_state: String,
    pub dirty_file_count: u64,
    pub generation_id: Option<String>,
}

impl Default for TraversalFreshness {
    fn default() -> Self {
        Self {
            source_state: "unknown".into(),
            dirty_file_count: 0,
            generation_id: None,
        }
    }
}

/// One node as the payload lists it.
#[derive(Debug, Clone)]
struct Row {
    id: String,
    kind: Option<String>,
    path: Option<String>,
    start_line: Option<i64>,
    end_line: Option<i64>,
}

impl Row {
    fn from_node(node: &GraphNode) -> Self {
        let evidence = node.evidence.first();
        Self {
            id: node.id.clone(),
            kind: Some(node.kind.clone()),
            path: node.path.clone().or_else(|| {
                evidence
                    .and_then(|entry| entry.get("path"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            }),
            start_line: evidence
                .and_then(|entry| entry.get("startLine"))
                .and_then(Value::as_i64),
            end_line: evidence
                .and_then(|entry| entry.get("endLine"))
                .and_then(Value::as_i64),
        }
    }

    fn bare(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            kind: None,
            path: None,
            start_line: None,
            end_line: None,
        }
    }

    fn value(&self) -> Value {
        json!({"id": self.id, "kind": self.kind, "path": self.path,
            "startLine": self.start_line, "endLine": self.end_line})
    }
}

fn edge_value(edge: &GraphEdge) -> Value {
    json!({"id": edge.id, "kind": edge.kind, "source": edge.source, "target": edge.target,
        "confidenceTier": edge_tier(edge)})
}

fn row_tokens(value: &Value) -> usize {
    ((value.to_string().chars().count() as f64) / 4.0)
        .ceil()
        .max(1.0) as usize
}

fn edge_rank(edge: &GraphEdge) -> usize {
    tier_rank(edge_tier(edge))
}

/// Result of a walk: nodes in discovery order, the edges touched, hop depths, and whether a
/// bound cut it.
pub struct Traversal<'a> {
    pub root: String,
    pub nodes: Vec<String>,
    pub edges: Vec<&'a GraphEdge>,
    pub depths: HashMap<String, usize>,
    pub truncated: bool,
}

struct Adjacency<'a> {
    outgoing: HashMap<&'a str, Vec<&'a GraphEdge>>,
    incoming: HashMap<&'a str, Vec<&'a GraphEdge>>,
}

fn adjacency(generation: &GraphGeneration) -> Adjacency<'_> {
    let mut outgoing: HashMap<&str, Vec<&GraphEdge>> = HashMap::new();
    let mut incoming: HashMap<&str, Vec<&GraphEdge>> = HashMap::new();
    for edge in &generation.edges {
        outgoing.entry(edge.source.as_str()).or_default().push(edge);
        if let Some(target) = edge.target.as_deref() {
            incoming.entry(target).or_default().push(edge);
        }
    }
    Adjacency { outgoing, incoming }
}

/// Breadth-first frontier from `node_id` to `depth` hops in `direction` (`out`, `in`, `both`).
pub fn indexed_neighbors<'a>(
    generation: &'a GraphGeneration,
    node_id: &str,
    direction: &str,
    depth: usize,
    max_nodes: usize,
    max_edges: usize,
) -> Traversal<'a> {
    let adjacent = adjacency(generation);
    let mut depths: HashMap<String, usize> = HashMap::new();
    depths.insert(node_id.to_owned(), 0);
    let mut nodes = vec![node_id.to_owned()];
    let mut edges: Vec<&GraphEdge> = Vec::new();
    let mut seen_edges: HashSet<&str> = HashSet::new();
    let mut frontier = vec![node_id.to_owned()];
    let mut truncated = false;
    'walk: for level in 0..depth.max(1) {
        let mut next = Vec::new();
        for id in &frontier {
            let outward = if direction == "in" {
                &[][..]
            } else {
                adjacent
                    .outgoing
                    .get(id.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
            };
            let inward = if direction == "out" {
                &[][..]
            } else {
                adjacent
                    .incoming
                    .get(id.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or(&[])
            };
            for (edge, is_out) in outward
                .iter()
                .map(|edge| (*edge, true))
                .chain(inward.iter().map(|edge| (*edge, false)))
            {
                if seen_edges.insert(edge.id.as_str()) {
                    if edges.len() >= max_edges {
                        truncated = true;
                        break 'walk;
                    }
                    edges.push(edge);
                }
                let other = if is_out {
                    edge.target.as_deref()
                } else {
                    Some(edge.source.as_str())
                };
                if let Some(other) = other {
                    if !depths.contains_key(other) {
                        if nodes.len() >= max_nodes {
                            truncated = true;
                            continue;
                        }
                        depths.insert(other.to_owned(), level + 1);
                        nodes.push(other.to_owned());
                        next.push(other.to_owned());
                    }
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    Traversal {
        root: node_id.to_owned(),
        nodes,
        edges,
        depths,
        truncated,
    }
}

/// Shortest directed path from `from` to `to` of at most `max_depth` edges.
pub fn indexed_path<'a>(
    generation: &'a GraphGeneration,
    from: &str,
    to: &str,
    max_depth: usize,
) -> Option<(Vec<String>, Vec<&'a GraphEdge>)> {
    let adjacent = adjacency(generation);
    let mut parent: HashMap<String, (String, &GraphEdge)> = HashMap::new();
    let mut visited: HashSet<String> = HashSet::from([from.to_owned()]);
    let mut queue: VecDeque<(String, usize)> = VecDeque::from([(from.to_owned(), 0)]);
    while let Some((current, hops)) = queue.pop_front() {
        if current == to {
            let mut ids = vec![current.clone()];
            let mut edges = Vec::new();
            let mut cursor = current;
            while let Some((previous, edge)) = parent.get(&cursor) {
                ids.push(previous.clone());
                edges.push(*edge);
                cursor = previous.clone();
            }
            ids.reverse();
            edges.reverse();
            return Some((ids, edges));
        }
        if hops >= max_depth {
            continue;
        }
        for edge in adjacent
            .outgoing
            .get(current.as_str())
            .into_iter()
            .flatten()
        {
            let Some(target) = edge.target.as_deref() else {
                continue;
            };
            if visited.insert(target.to_owned()) {
                parent.insert(target.to_owned(), (current.clone(), *edge));
                queue.push_back((target.to_owned(), hops + 1));
            }
        }
    }
    None
}

fn freshness_fields(freshness: &TraversalFreshness, generation_id: &str) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("generationId".into(), json!(generation_id));
    fields.insert("sourceState".into(), json!(freshness.source_state));
    fields.insert("dirtyFileCount".into(), json!(freshness.dirty_file_count));
    fields
}

struct Payload<'a> {
    provider: &'a str,
    freshness: &'a TraversalFreshness,
    kind: &'a str,
    rows: Vec<Row>,
    edges: Vec<&'a GraphEdge>,
    depths: &'a HashMap<String, usize>,
    root: Option<&'a str>,
    budget: usize,
    cursor: Option<&'a str>,
    binding: &'a Map<String, Value>,
    /// Most nodes and edges on this page. Not part of the cursor binding.
    page_rows: usize,
}

fn bounded_payload(payload: Payload<'_>) -> Result<Value, BlueprintError> {
    let Payload {
        provider,
        freshness,
        kind,
        rows,
        edges,
        depths,
        root,
        budget,
        cursor,
        binding,
        page_rows,
    } = payload;
    let mut degree: HashMap<&str, usize> = HashMap::new();
    let mut node_tier: HashMap<&str, usize> = HashMap::new();
    for edge in &edges {
        *degree.entry(edge.source.as_str()).or_default() += 1;
        let rank = edge_rank(edge);
        for id in [Some(edge.source.as_str()), edge.target.as_deref()]
            .into_iter()
            .flatten()
        {
            let slot = node_tier.entry(id).or_insert(99);
            *slot = (*slot).min(rank);
        }
        if let Some(target) = edge.target.as_deref() {
            *degree.entry(target).or_default() += 1;
        }
    }
    let depth_of = |id: &str| depths.get(id).copied().unwrap_or(99);
    let mut ranked_nodes: Vec<&Row> = rows.iter().collect();
    ranked_nodes.sort_by(|left, right| {
        let left_root = root == Some(left.id.as_str());
        let right_root = root == Some(right.id.as_str());
        right_root
            .cmp(&left_root)
            .then(
                node_tier
                    .get(left.id.as_str())
                    .unwrap_or(&99)
                    .cmp(node_tier.get(right.id.as_str()).unwrap_or(&99)),
            )
            .then(
                degree
                    .get(right.id.as_str())
                    .unwrap_or(&0)
                    .cmp(degree.get(left.id.as_str()).unwrap_or(&0)),
            )
            .then(depth_of(&left.id).cmp(&depth_of(&right.id)))
            .then(left.id.cmp(&right.id))
    });
    let mut ranked_edges: Vec<&GraphEdge> = edges.clone();
    ranked_edges.sort_by(|left, right| {
        let span = |edge: &GraphEdge| {
            depth_of(&edge.source).min(edge.target.as_deref().map_or(99, depth_of))
        };
        edge_rank(left)
            .cmp(&edge_rank(right))
            .then(span(left).cmp(&span(right)))
            .then(left.id.cmp(&right.id))
    });
    let (start_node, start_edge) =
        decode_traversal_cursor(cursor, binding, ranked_nodes.len(), ranked_edges.len())?;
    let mut selected_nodes = Vec::new();
    let mut selected_edges = Vec::new();
    let mut used = 0usize;
    let mut node_index = start_node;
    let mut edge_index = start_edge;
    while node_index < ranked_nodes.len() {
        let value = ranked_nodes[node_index].value();
        let cost = row_tokens(&value);
        let taken = selected_nodes.len() + selected_edges.len();
        if (used + cost > budget || taken >= page_rows) && taken > 0 {
            break;
        }
        selected_nodes.push(value);
        used += cost;
        node_index += 1;
    }
    while edge_index < ranked_edges.len() {
        let value = edge_value(ranked_edges[edge_index]);
        let cost = row_tokens(&value);
        let taken = selected_nodes.len() + selected_edges.len();
        if (used + cost > budget || taken >= page_rows) && taken > 0 {
            break;
        }
        selected_edges.push(value);
        used += cost;
        edge_index += 1;
    }
    let truncated = node_index < ranked_nodes.len() || edge_index < ranked_edges.len();
    let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
    for edge in &edges {
        *by_kind.entry(edge.kind.as_str()).or_default() += 1;
    }
    let generation_id = binding
        .get("generationId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut out = Map::new();
    out.insert("schemaVersion".into(), json!(2));
    out.insert("provider".into(), json!(provider));
    out.insert("kind".into(), json!(kind));
    out.extend(freshness_fields(freshness, generation_id));
    if let Some(root) = root {
        out.insert("root".into(), json!(root));
    }
    out.insert(
        "counts".into(),
        json!({"nodes": rows.len(), "edges": edges.len(), "edgesByKind": by_kind}),
    );
    out.insert("nodes".into(), Value::Array(selected_nodes));
    out.insert("edges".into(), Value::Array(selected_edges));
    out.insert("truncated".into(), json!(truncated));
    out.insert(
        "continuationCursor".into(),
        if truncated {
            json!(encode_traversal_cursor(binding, node_index, edge_index))
        } else {
            Value::Null
        },
    );
    out.insert("budget".into(), json!(budget));
    Ok(Value::Object(out))
}

fn node_index(generation: &GraphGeneration) -> HashMap<&str, &GraphNode> {
    generation
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect()
}

fn rows_for(ids: &[String], nodes: &HashMap<&str, &GraphNode>) -> Vec<Row> {
    ids.iter()
        .filter_map(|id| nodes.get(id.as_str()).map(|node| Row::from_node(node)))
        .collect()
}

/// Options shared by the bounded views.
#[derive(Debug, Clone)]
pub struct TraverseOptions {
    pub node_id: String,
    pub direction: String,
    pub depth: usize,
    pub from: String,
    pub to: String,
    pub max_depth: usize,
    pub budget: usize,
    pub cursor: Option<String>,
    pub max_nodes: usize,
    pub max_edges: usize,
    pub freshness: TraversalFreshness,
    pub repository: Option<String>,
}

impl Default for TraverseOptions {
    fn default() -> Self {
        Self {
            node_id: String::new(),
            direction: "both".into(),
            depth: 1,
            from: String::new(),
            to: String::new(),
            max_depth: 5,
            budget: DEFAULT_BUDGET,
            cursor: None,
            max_nodes: DEFAULT_MAX_NODES,
            max_edges: DEFAULT_MAX_EDGES,
            freshness: TraversalFreshness::default(),
            repository: None,
        }
    }
}

/// The cursor binding of `neighbors`: the caps shape the ranked list a cursor offsets into.
fn neighbors_parameters(depth: usize, options: &TraverseOptions) -> Value {
    json!({"root": options.node_id, "direction": options.direction, "depth": depth,
        "budget": options.budget, "maxNodes": options.max_nodes, "maxEdges": options.max_edges,
        "policy": "ranked_neighborhood_v1"})
}

/// The cursor binding of `impact`, with the caps that shape its ranked list.
fn impact_parameters(depth: usize, options: &TraverseOptions) -> Value {
    json!({"root": options.node_id, "depth": depth, "budget": options.budget,
        "maxNodes": options.max_nodes, "maxEdges": options.max_edges,
        "policy": "ranked_upstream_impact_v1"})
}

fn binding_for(
    generation: &GraphGeneration,
    options: &TraverseOptions,
    kind: &str,
    parameters: Value,
) -> Result<Map<String, Value>, BlueprintError> {
    traversal_binding(
        &generation.generation_id,
        options
            .repository
            .as_deref()
            .or(Some(generation.repo_root.as_str())),
        kind,
        parameters,
        options.freshness.generation_id.as_deref(),
    )
}

fn with_truncation(mut payload: Value, walk_truncated: bool) -> Value {
    if walk_truncated {
        if let Some(object) = payload.as_object_mut() {
            object.insert("truncated".into(), json!(true));
            object.insert(
                "omissions".into(),
                json!([{"reason": "bound_reached", "layer": "frontier"}]),
            );
        }
    }
    payload
}

/// `neighbors`: the ranked, budgeted neighbourhood of `options.node_id`.
pub fn bounded_neighbors(
    generation: &GraphGeneration,
    options: &TraverseOptions,
) -> Result<Value, BlueprintError> {
    neighbors_page(generation, options, usize::MAX)
}

fn neighbors_page(
    generation: &GraphGeneration,
    options: &TraverseOptions,
    page_rows: usize,
) -> Result<Value, BlueprintError> {
    let depth = options.depth.max(1);
    let binding = binding_for(
        generation,
        options,
        "neighbors",
        neighbors_parameters(depth, options),
    )?;
    let walk = indexed_neighbors(
        generation,
        &options.node_id,
        &options.direction,
        depth,
        options.max_nodes,
        options.max_edges,
    );
    let nodes = node_index(generation);
    let payload = bounded_payload(Payload {
        provider: &generation.provider,
        freshness: &options.freshness,
        kind: "neighbors",
        rows: rows_for(&walk.nodes, &nodes),
        edges: walk.edges.clone(),
        depths: &walk.depths,
        root: Some(&walk.root),
        budget: options.budget,
        cursor: options.cursor.as_deref(),
        binding: &binding,
        page_rows,
    })?;
    Ok(with_truncation(payload, walk.truncated))
}

/// `impact`: the upstream (incoming) closure of `options.node_id`.
pub fn bounded_impact(
    generation: &GraphGeneration,
    options: &TraverseOptions,
) -> Result<Value, BlueprintError> {
    impact_page(generation, options, usize::MAX)
}

fn impact_page(
    generation: &GraphGeneration,
    options: &TraverseOptions,
    page_rows: usize,
) -> Result<Value, BlueprintError> {
    let depth = if options.depth == 0 { 3 } else { options.depth };
    let binding = binding_for(
        generation,
        options,
        "impact",
        impact_parameters(depth, options),
    )?;
    let walk = indexed_neighbors(
        generation,
        &options.node_id,
        "in",
        depth,
        options.max_nodes,
        options.max_edges,
    );
    let nodes = node_index(generation);
    let target = nodes
        .get(options.node_id.as_str())
        .map(|node| Row::from_node(node))
        .unwrap_or_else(|| Row::bare(&options.node_id));
    let mut rows = vec![target.clone()];
    rows.extend(
        rows_for(&walk.nodes, &nodes)
            .into_iter()
            .filter(|row| row.id != options.node_id),
    );
    let mut payload = bounded_payload(Payload {
        provider: &generation.provider,
        freshness: &options.freshness,
        kind: "impact",
        rows,
        edges: walk.edges.clone(),
        depths: &walk.depths,
        root: Some(&options.node_id),
        budget: options.budget,
        cursor: options.cursor.as_deref(),
        binding: &binding,
        page_rows,
    })?;
    if let Some(object) = payload.as_object_mut() {
        let listed = object.remove("nodes").unwrap_or(Value::Null);
        let impacted: Vec<Value> = listed
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter(|item| {
                        item.get("id").and_then(Value::as_str) != Some(options.node_id.as_str())
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        object.insert("target".into(), target.value());
        object.insert("impacted".into(), Value::Array(impacted));
    }
    Ok(with_truncation(payload, walk.truncated))
}

/// `path`: the shortest directed path between two node ids.
pub fn bounded_path(
    generation: &GraphGeneration,
    options: &TraverseOptions,
) -> Result<Value, BlueprintError> {
    path_page(generation, options, usize::MAX)
}

fn path_page(
    generation: &GraphGeneration,
    options: &TraverseOptions,
    page_rows: usize,
) -> Result<Value, BlueprintError> {
    let max_depth = options.max_depth.max(1);
    let binding = binding_for(
        generation,
        options,
        "path",
        json!({"from": options.from, "to": options.to, "maxDepth": max_depth,
            "budget": options.budget, "policy": "directed_outgoing_shortest_path_v1"}),
    )?;
    let found = indexed_path(generation, &options.from, &options.to, max_depth);
    let nodes = node_index(generation);
    let (ids, edges) = found.clone().unwrap_or_default();
    let depths: HashMap<String, usize> = ids
        .iter()
        .enumerate()
        .map(|(index, id)| (id.clone(), index))
        .collect();
    let mut payload = bounded_payload(Payload {
        provider: &generation.provider,
        freshness: &options.freshness,
        kind: "path",
        rows: rows_for(&ids, &nodes),
        edges,
        depths: &depths,
        root: Some(&options.from),
        budget: options.budget,
        cursor: options.cursor.as_deref(),
        binding: &binding,
        page_rows,
    })?;
    if let Some(object) = payload.as_object_mut() {
        let listed = object.remove("nodes").unwrap_or(Value::Null);
        object.insert("path".into(), listed);
        object.insert("from".into(), json!(options.from));
        object.insert("to".into(), json!(options.to));
        object.insert("found".into(), json!(found.is_some()));
    }
    Ok(payload)
}

fn architecture_sample(
    generation: &GraphGeneration,
) -> (Vec<&GraphNode>, usize, usize, BTreeMap<String, usize>) {
    let mut incoming: HashSet<&str> = HashSet::new();
    let mut outgoing: HashSet<&str> = HashSet::new();
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    for edge in &generation.edges {
        outgoing.insert(edge.source.as_str());
        if let Some(target) = edge.target.as_deref() {
            incoming.insert(target);
        }
        *by_kind.entry(edge.kind.clone()).or_default() += 1;
    }
    let entry_ids: Vec<&str> = generation
        .nodes
        .iter()
        .filter(|node| {
            node.kind == "symbol"
                && outgoing.contains(node.id.as_str())
                && !incoming.contains(node.id.as_str())
        })
        .map(|node| node.id.as_str())
        .collect();
    let mut terminal_ids: Vec<&str> = Vec::new();
    let mut seen_terminal: HashSet<&str> = HashSet::new();
    for edge in &generation.edges {
        if let Some(target) = edge.target.as_deref() {
            if !outgoing.contains(target) && seen_terminal.insert(target) {
                terminal_ids.push(target);
            }
        }
    }
    let mut sample_ids: Vec<&str> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for id in entry_ids.iter().chain(terminal_ids.iter()) {
        if seen.insert(id) {
            sample_ids.push(id);
        }
    }
    let index = node_index(generation);
    let samples: Vec<&GraphNode> = sample_ids
        .iter()
        .filter_map(|id| index.get(id).copied())
        .collect();
    (samples, entry_ids.len(), terminal_ids.len(), by_kind)
}

/// `architecture`: entry points, terminals and a ranked sample of them.
pub fn bounded_architecture(
    generation: &GraphGeneration,
    options: &TraverseOptions,
) -> Result<Value, BlueprintError> {
    architecture_page(generation, options, usize::MAX)
}

fn architecture_page(
    generation: &GraphGeneration,
    options: &TraverseOptions,
    page_rows: usize,
) -> Result<Value, BlueprintError> {
    let budget = options.budget;
    let binding = binding_for(
        generation,
        options,
        "architecture",
        json!({"budget": budget, "policy": "ranked_architecture_examples_v1"}),
    )?;
    let (samples, entries, terminals, by_kind) = architecture_sample(generation);
    let rows: Vec<Row> = samples.iter().map(|node| Row::from_node(node)).collect();
    let payload = bounded_payload(Payload {
        provider: &generation.provider,
        freshness: &options.freshness,
        kind: "architecture",
        rows,
        edges: Vec::new(),
        depths: &HashMap::new(),
        root: None,
        budget,
        cursor: options.cursor.as_deref(),
        binding: &binding,
        page_rows,
    })?;
    let files = generation
        .nodes
        .iter()
        .filter(|node| node.kind == "file")
        .count();
    let symbols = generation
        .nodes
        .iter()
        .filter(|node| node.kind == "symbol")
        .count();
    let mut out = Map::new();
    out.insert("schemaVersion".into(), json!(2));
    out.insert("provider".into(), payload["provider"].clone());
    out.insert("kind".into(), json!("architecture"));
    out.extend(freshness_fields(
        &options.freshness,
        &generation.generation_id,
    ));
    out.insert(
        "counts".into(),
        json!({"nodes": files + symbols, "files": files, "symbols": symbols,
            "edges": generation.edges.len(), "edgesByKind": by_kind}),
    );
    out.insert("entryPoints".into(), json!(entries));
    out.insert("terminals".into(), json!(terminals));
    out.insert("examples".into(), payload["nodes"].clone());
    out.insert("truncated".into(), payload["truncated"].clone());
    out.insert(
        "continuationCursor".into(),
        payload["continuationCursor"].clone(),
    );
    out.insert("budget".into(), json!(budget));
    Ok(Value::Object(out))
}

fn cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text
            .replace('\t', "\\t")
            .replace('\n', "\\n")
            .replace('\r', "\\r"),
        other => other.to_string(),
    }
}

/// The line-oriented encoding of a payload (`encodeTabular`).
pub fn encode_tabular(payload: &Value) -> String {
    let text = |key: &str| payload.get(key).map(cell).unwrap_or_default();
    let mut lines = vec![
        format!(
            "schemaVersion={} provider={} kind={}",
            text("schemaVersion"),
            text("provider"),
            text("kind")
        ),
        format!(
            "generationId={} sourceState={} dirtyFileCount={}",
            text("generationId"),
            payload
                .get("sourceState")
                .map(cell)
                .unwrap_or_else(|| "unknown".into()),
            payload
                .get("dirtyFileCount")
                .map(cell)
                .unwrap_or_else(|| "0".into())
        ),
        format!(
            "truncated={} continuationCursor={}",
            payload
                .get("truncated")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            text("continuationCursor")
        ),
    ];
    if let Some(counts) = payload.get("counts").and_then(Value::as_object) {
        for (key, value) in counts {
            let rendered = if value.is_object() {
                value.to_string()
            } else {
                cell(value)
            };
            lines.push(format!("count.{key}={rendered}"));
        }
    }
    if payload.get("root").is_some() {
        lines.push(format!("root={}", text("root")));
    }
    if payload.get("from").is_some() {
        lines.push(format!(
            "from={} to={} found={}",
            text("from"),
            text("to"),
            payload
                .get("found")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        ));
    }
    let node_line = |row: &Value| {
        ["id", "kind", "path", "startLine", "endLine"]
            .iter()
            .map(|key| row.get(*key).map(cell).unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\t")
    };
    if let Some(examples) = payload.get("examples").and_then(Value::as_array) {
        lines.push("examples[id kind path startLine endLine]".into());
        lines.extend(examples.iter().map(node_line));
    }
    let rows: Option<Vec<Value>> = payload
        .get("nodes")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| payload.get("path").and_then(Value::as_array).cloned())
        .or_else(|| {
            payload
                .get("impacted")
                .and_then(Value::as_array)
                .map(|items| {
                    let mut all: Vec<Value> = payload.get("target").cloned().into_iter().collect();
                    all.extend(items.iter().cloned());
                    all
                })
        });
    if let Some(rows) = rows {
        lines.push("nodes[id kind path startLine endLine]".into());
        lines.extend(rows.iter().map(node_line));
    }
    if let Some(edges) = payload.get("edges").and_then(Value::as_array) {
        lines.push("edges[id kind source target confidenceTier]".into());
        for row in edges {
            lines.push(
                ["id", "kind", "source", "target", "confidenceTier"]
                    .iter()
                    .map(|key| row.get(*key).map(cell).unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join("\t"),
            );
        }
    }
    format!("{}\n", lines.join("\n"))
}

fn escape_label(value: &str) -> String {
    value
        .replace('\\', "/")
        .replace('"', "'")
        .replace('\n', " ")
        .replace('\r', "")
}

fn node_label(node: &GraphNode) -> String {
    let qualified = node
        .evidence
        .first()
        .and_then(|entry| entry.get("qualifiedName"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    let label = qualified
        .or(node.name.as_deref().filter(|value| !value.is_empty()))
        .or(node.path.as_deref().filter(|value| !value.is_empty()))
        .unwrap_or(&node.id);
    let redacted = crate::lib_redaction::redact_for_egress(&Value::from(label), true);
    let label = redacted.as_str().unwrap_or("");
    format!(
        "{}:{}",
        node.kind,
        label.chars().take(80).collect::<String>()
    )
}

/// The Mermaid flowchart of a view: `neighbors`, `path`, `impact` or `architecture`.
pub fn graph_mermaid(
    generation: &GraphGeneration,
    view: &str,
    options: &TraverseOptions,
    limit: usize,
) -> String {
    let limit = limit.max(1);
    let index = node_index(generation);
    let (payload_nodes, payload_edges, payload_truncated): (
        Vec<&GraphNode>,
        Vec<&GraphEdge>,
        bool,
    ) = match view {
        "neighbors" => {
            let walk = indexed_neighbors(
                generation,
                &options.node_id,
                &options.direction,
                options.depth.max(1),
                options.max_nodes,
                options.max_edges,
            );
            (
                walk.nodes
                    .iter()
                    .filter_map(|id| index.get(id.as_str()).copied())
                    .collect(),
                walk.edges.clone(),
                walk.truncated,
            )
        }
        "path" => match indexed_path(
            generation,
            &options.from,
            &options.to,
            options.max_depth.max(1),
        ) {
            Some((ids, edges)) => (
                ids.iter()
                    .filter_map(|id| index.get(id.as_str()).copied())
                    .collect(),
                edges,
                false,
            ),
            None => (Vec::new(), Vec::new(), false),
        },
        "impact" => {
            let walk = indexed_neighbors(
                generation,
                &options.node_id,
                "in",
                if options.depth == 0 { 3 } else { options.depth },
                options.max_nodes,
                options.max_edges,
            );
            (
                walk.nodes
                    .iter()
                    .filter_map(|id| index.get(id.as_str()).copied())
                    .collect(),
                walk.edges.clone(),
                walk.truncated,
            )
        }
        _ => {
            let (samples, _, _, _) = architecture_sample(generation);
            let truncated = samples.len() > limit;
            (samples, Vec::new(), truncated)
        }
    };
    let by_id: HashMap<&str, &GraphNode> = payload_nodes
        .iter()
        .map(|node| (node.id.as_str(), *node))
        .collect();
    let mut candidates: Vec<&GraphNode> = Vec::new();
    for edge in &payload_edges {
        if let Some(node) = by_id.get(edge.source.as_str()) {
            candidates.push(node);
        }
        if let Some(node) = edge.target.as_deref().and_then(|id| by_id.get(id)) {
            candidates.push(node);
        }
    }
    candidates.extend(payload_nodes.iter().copied());
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut unique: Vec<&GraphNode> = candidates
        .into_iter()
        .filter(|node| seen.insert(node.id.as_str()))
        .collect();
    unique.sort_by(|left, right| left.id.cmp(&right.id));
    unique.truncate(limit);
    let ids: HashSet<&str> = unique.iter().map(|node| node.id.as_str()).collect();
    let mut edges: Vec<&GraphEdge> = payload_edges
        .iter()
        .copied()
        .filter(|edge| {
            ids.contains(edge.source.as_str())
                && edge
                    .target
                    .as_deref()
                    .is_some_and(|target| ids.contains(target))
        })
        .collect();
    edges.sort_by_key(|edge| {
        format!(
            "{}:{}:{}",
            edge.source,
            edge.target.as_deref().unwrap_or(""),
            edge.kind
        )
    });
    edges.truncate(limit * 2);
    let aliases: HashMap<&str, String> = unique
        .iter()
        .enumerate()
        .map(|(position, node)| (node.id.as_str(), format!("n{position}")))
        .collect();
    let truncated = payload_truncated
        || unique.len() < payload_nodes.len()
        || edges.len() < payload_edges.len();
    let mut lines = vec![
        "flowchart LR".to_owned(),
        format!("%% provider: {}", generation.provider),
        format!("%% view: {view}"),
        format!("%% truncated: {truncated}"),
    ];
    for node in &unique {
        lines.push(format!(
            "  {}[\"{}\"]",
            aliases[node.id.as_str()],
            escape_label(&node_label(node))
        ));
    }
    for edge in &edges {
        if let Some(target) = edge.target.as_deref() {
            lines.push(format!(
                "  {} -->|\"{}\"| {}",
                aliases[edge.source.as_str()],
                escape_label(&edge.kind),
                aliases[target]
            ));
        }
    }
    format!("{}\n", lines.join("\n"))
}

fn text_input<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| input.get(*key).and_then(Value::as_str))
}

fn size_input(input: &Value, key: &str) -> Option<usize> {
    input
        .get(key)
        .and_then(Value::as_u64)
        .map(|value| value as usize)
}

/// The `traverse` operation: `input.kind` is `neighbors` (default), `impact`, `path`,
/// `architecture` or `mermaid` (with `view`); `format: "tabular"` adds `tabular` text.
pub fn execute(
    generation: &GraphGeneration,
    input: &Value,
    freshness: TraversalFreshness,
) -> Result<Value, BlueprintError> {
    let mut options = TraverseOptions {
        freshness,
        ..TraverseOptions::default()
    };
    options.node_id = text_input(input, &["nodeId", "node", "seed", "target"])
        .unwrap_or_default()
        .to_owned();
    if let Some(direction) = text_input(input, &["direction"]) {
        if !["in", "out", "both"].contains(&direction) {
            return Err(BlueprintError::invalid("direction must be in, out or both"));
        }
        options.direction = direction.to_owned();
    }
    options.depth = size_input(input, "depth").unwrap_or(0);
    options.from = text_input(input, &["from"]).unwrap_or_default().to_owned();
    options.to = text_input(input, &["to"]).unwrap_or_default().to_owned();
    options.max_depth = size_input(input, "maxDepth").unwrap_or(5);
    options.budget = size_input(input, "budget")
        .filter(|budget| *budget > 0)
        .unwrap_or(DEFAULT_BUDGET);
    options.cursor = text_input(input, &["cursor"]).map(str::to_owned);
    options.max_nodes = size_input(input, "maxNodes").unwrap_or(DEFAULT_MAX_NODES);
    options.max_edges = size_input(input, "maxEdges").unwrap_or(DEFAULT_MAX_EDGES);
    let page_rows = size_input(input, "pageRows").unwrap_or(usize::MAX);
    let kind = text_input(input, &["kind"]).unwrap_or("neighbors");
    let mut result = match kind {
        "neighbors" => {
            if options.node_id.is_empty() {
                return Err(BlueprintError::missing("input.nodeId"));
            }
            neighbors_page(generation, &options, page_rows)?
        }
        "impact" => {
            if options.node_id.is_empty() {
                return Err(BlueprintError::missing("input.nodeId"));
            }
            impact_page(generation, &options, page_rows)?
        }
        "path" => {
            if options.from.is_empty() || options.to.is_empty() {
                return Err(BlueprintError::missing("input.from and input.to"));
            }
            path_page(generation, &options, page_rows)?
        }
        "architecture" => architecture_page(generation, &options, page_rows)?,
        "mermaid" => {
            let view = text_input(input, &["view"]).unwrap_or("architecture");
            let limit = size_input(input, "limit").unwrap_or(60);
            json!({"schemaVersion": 1, "kind": "mermaid", "view": view,
                "generationId": generation.generation_id,
                "text": graph_mermaid(generation, view, &options, limit)})
        }
        other => {
            return Err(BlueprintError::invalid(format!(
                "unsupported traverse kind: {other}"
            )));
        }
    };
    if text_input(input, &["format"]) == Some("tabular") && kind != "mermaid" {
        let tabular = encode_tabular(&result);
        result["tabular"] = json!(tabular);
    }
    Ok(result)
}

#[cfg(test)]
mod tabular_cell_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tab_or_newline_in_a_node_path_stays_on_its_row() {
        let payload = json!({"nodes": [{"id": "n1", "kind": "file", "path": "a\tb\nc.rs", "startLine": 1, "endLine": 2}]});
        let text = encode_tabular(&payload);
        let rows: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("n1\t"))
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].split('\t').count(), 5);
    }
}

#[cfg(test)]
mod cursor_binding_tests {
    use super::*;

    #[test]
    fn a_cursor_binds_the_node_caps_that_shape_its_list() {
        let ten = TraverseOptions {
            max_nodes: 10,
            ..TraverseOptions::default()
        };
        let twenty = TraverseOptions {
            max_nodes: 20,
            ..TraverseOptions::default()
        };
        assert_ne!(
            neighbors_parameters(2, &ten),
            neighbors_parameters(2, &twenty)
        );
        assert_ne!(impact_parameters(2, &ten), impact_parameters(2, &twenty));
    }
}
