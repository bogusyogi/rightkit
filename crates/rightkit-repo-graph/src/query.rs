//! Native, generation-bound Blueprint query projections.
//!
//! This module projects [`GraphGeneration`] & reports bounded work explicitly.
//! Task-seed indexes are generation-bound;
//! Blueprint's hybrid index owns derived-vector storage & inference.

use crate::api::{BlueprintError, BlueprintRequest, RequestContext};
use crate::bm25_index::{build_bm25_code_index, Bm25CodeIndex, GenerationNodeView, SearchOptions};
use crate::contracts::{BlueprintCandidateSetV1, BlueprintCandidateV1};
use crate::graph::GraphGeneration;
use crate::hybrid_task::{self, DenseTaskResult};
use crate::model::{GraphEdge, GraphNode, Operation, MAX_RESPONSE_BYTES};
use crate::recall_circuit::{self, AtomicPath};
use serde_json::{json, Map, Value};
use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

const TASK_INDEX_GENERATIONS: usize = 4;

type TaskIndexCache = Mutex<Vec<(String, Arc<Bm25CodeIndex>)>>;
type AdjacentResult<'a> = Result<
    (
        BTreeSet<String>,
        Vec<&'a GraphEdge>,
        BTreeMap<String, usize>,
        Vec<Value>,
    ),
    BlueprintError,
>;
type PathsResult<'a> = Result<(Vec<(Vec<String>, Vec<&'a GraphEdge>)>, Vec<Value>), BlueprintError>;

/// The node ids and edges of one path.
type Path<'a> = (Vec<String>, Vec<&'a GraphEdge>);

/// What the task-seed index is built from: the generation and which of its
/// nodes are here. An indexed read holds only the rows its request needs, under
/// the whole generation's id.
fn task_index_key(generation: &GraphGeneration) -> String {
    let mut nodes = DefaultHasher::new();
    for node in &generation.nodes {
        node.id.hash(&mut nodes);
    }
    format!("{}:{:016x}", generation.generation_id, nodes.finish())
}

/// Parsed-symbol BM25 index for one generation or slice of it, built once and
/// reused while the same nodes are served.
fn task_seed_index(generation: &GraphGeneration) -> Arc<Bm25CodeIndex> {
    static CACHE: OnceLock<TaskIndexCache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let key = task_index_key(generation);
    if let Ok(entries) = cache.lock() {
        if let Some((_, index)) = entries.iter().find(|(id, _)| *id == key) {
            return Arc::clone(index);
        }
    }
    let views: Vec<GenerationNodeView> = generation
        .nodes
        .iter()
        .map(|node| {
            let evidence = node.evidence.first().cloned().unwrap_or(Value::Null);
            let text = |key: &str| evidence.get(key).and_then(Value::as_str).map(str::to_owned);
            GenerationNodeView {
                id: node.id.clone(),
                kind: node.kind.clone(),
                name: node.name.clone(),
                path: node.path.clone(),
                qualified_name: text("qualifiedName"),
                signature: text("signature"),
                labels: evidence
                    .get("labels")
                    .and_then(Value::as_array)
                    .map(|labels| {
                        labels
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default(),
                ..Default::default()
            }
        })
        .collect();
    let index = Arc::new(build_bm25_code_index(&views));
    if let Ok(mut entries) = cache.lock() {
        entries.retain(|(id, _)| *id != key);
        if entries.len() >= TASK_INDEX_GENERATIONS {
            entries.remove(0);
        }
        entries.push((key, Arc::clone(&index)));
    }
    index
}

/// Task-text seed candidates in BM25 relevance order.
fn ranked_task_seeds<'a>(
    generation: &'a GraphGeneration,
    task: &str,
    max_seeds: usize,
) -> Option<Vec<&'a GraphNode>> {
    if task.trim().is_empty() {
        return None;
    }
    let hits = task_seed_index(generation).search(
        task,
        SearchOptions {
            limit: (max_seeds + 1) as i64,
        },
    );
    if hits.is_empty() {
        return None;
    }
    let by_id: HashMap<&str, &GraphNode> = generation
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    Some(
        hits.iter()
            .filter_map(|hit| by_id.get(hit.id.as_str()).copied())
            .collect(),
    )
}

#[derive(Clone, Copy)]
struct Limits {
    seeds: usize,
    depth: usize,
    fanout: usize,
    nodes: usize,
    edges: usize,
    paths: usize,
    path_len: usize,
    candidates: usize,
    bytes: usize,
}

impl Limits {
    fn from(request: &BlueprintRequest, context: &RequestContext) -> Self {
        let input = &request.input;
        let number = |name: &str, fallback: usize| {
            input
                .get(name)
                .and_then(Value::as_u64)
                .map(|v| v as usize)
                .unwrap_or(fallback)
        };
        Self {
            seeds: number("maxSeeds", 8).min(context.bounds.max_candidates),
            depth: number("maxDepth", 3),
            fanout: number("maxFanout", 64),
            nodes: number("maxNodes", 512),
            edges: number("maxEdges", 1024),
            paths: number("maxPaths", context.bounds.max_paths).min(context.bounds.max_paths),
            path_len: number("maxPathLength", 32),
            candidates: number(
                "maxCandidates",
                number("limit", context.bounds.max_candidates),
            )
            .min(context.bounds.max_candidates),
            bytes: number("maxBytes", context.bounds.max_response_bytes),
        }
    }
}

fn text(node: &GraphNode) -> Vec<String> {
    let mut fields = Vec::new();
    if let Some(v) = &node.name {
        fields.push(v.clone());
    }
    if let Some(v) = &node.path {
        fields.push(v.clone());
    }
    for evidence in &node.evidence {
        // Provider projections keep their domain attributes in evidence so
        // the closed V1 graph shape remains stable. Include those searchable
        // fields in the native text surface; absent fields are harmless and
        // provider-specific values never become graph authority.
        for key in [
            "qualifiedName",
            "text",
            "symbol",
            "displayName",
            "resourceName",
            "routePath",
            "topic",
            "action",
            "kindName",
        ] {
            if let Some(v) = evidence.get(key).and_then(Value::as_str) {
                fields.push(v.to_owned());
            }
        }
    }
    fields
}

fn norm(value: &str) -> String {
    value.replace('\\', "/").to_ascii_lowercase()
}
fn requested(input: &Value, key: &str) -> Value {
    input.get(key).cloned().unwrap_or(Value::Null)
}
fn envelope(
    _request: &BlueprintRequest,
    generation_id: &str,
    state: &str,
    mut body: Map<String, Value>,
) -> Value {
    body.insert("schemaVersion".into(), json!(1));
    body.insert("generationId".into(), json!(generation_id));
    body.insert("state".into(), json!(state));
    Value::Object(body)
}
fn omission(reason: &str, count: Option<usize>) -> Value {
    match count {
        Some(n) => json!({"reason": reason, "count": n}),
        None => json!({"reason": reason}),
    }
}
fn check(context: &RequestContext) -> Result<(), BlueprintError> {
    context.check()
}
fn stale(request: &BlueprintRequest, generation: &GraphGeneration) -> bool {
    request
        .generation
        .as_deref()
        .is_some_and(|id| id != generation.generation_id)
        || request
            .input
            .get("generation")
            .and_then(Value::as_str)
            .is_some_and(|id| id != generation.generation_id)
}

fn node_map(generation: &GraphGeneration) -> BTreeMap<&str, &GraphNode> {
    generation
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n))
        .collect()
}
fn node_value(node: &GraphNode) -> Value {
    serde_json::to_value(node).unwrap_or_else(|_| json!({"id":node.id}))
}
fn edge_value(edge: &GraphEdge) -> Value {
    serde_json::to_value(edge).unwrap_or_else(|_| json!({"id":edge.id}))
}

fn source_evidence(node: &GraphNode) -> Option<(&str, &str)> {
    let path = node.path.as_deref()?;
    let hash = node.evidence.iter().find_map(|e| {
        (e.get("path").and_then(Value::as_str) == Some(path))
            .then(|| e.get("contentHash").and_then(Value::as_str))
            .flatten()
    })?;
    (!path.is_empty() && !hash.is_empty()).then_some((path, hash))
}

fn source_bound_candidate(node: &GraphNode) -> Result<BlueprintCandidateV1, Value> {
    let Some((source_ref, source_hash)) = source_evidence(node) else {
        return Err(omission("source_evidence_missing", None));
    };
    let text = node.name.clone().unwrap_or_else(|| source_ref.to_owned());
    Ok(BlueprintCandidateV1 {
        id: node.id.clone(),
        layer: 3,
        provider: None,
        source_kind: "graph".into(),
        source_ref: source_ref.to_owned(),
        source_hash: source_hash.to_owned(),
        trust_class: "workspace_tracked".into(),
        instruction_policy: "data_only".into(),
        // Blueprint exposes graph evidence but does not rank across providers.
        provider_score: 0.0,
        score_components: BTreeMap::new(),
        base_commit: None,
        overlay_digest: None,
        freshness_class: Some("current".into()),
        snapshot_id: None,
        estimated_tokens: crate::token_budget::slice_tokens(node.evidence.first())
            .min(u64::from(u32::MAX)) as u32,
        protected: false,
        exact: true,
        recoverable: true,
        resolver: "blueprint_graph_generation".into(),
        text,
    })
}

fn candidate_set<'a>(
    state: &str,
    nodes: impl IntoIterator<Item = &'a GraphNode>,
    total_known_count: Option<usize>,
    truncated: bool,
    mut omissions: Vec<Value>,
) -> Value {
    let mut candidates = Vec::new();
    for node in nodes {
        match source_bound_candidate(node) {
            Ok(candidate) => candidates.push(candidate),
            Err(omission) => omissions.push(omission),
        }
    }
    let coverage = if state == "complete" && !truncated && omissions.is_empty() {
        "complete"
    } else {
        "partial"
    };
    let state = if state == "complete" && coverage == "partial" {
        "partial"
    } else {
        state
    };
    let set = BlueprintCandidateSetV1 {
        schema_version: 1,
        state: state.to_owned(),
        candidate_count: candidates.len() as u64,
        candidates,
        total_known_count: total_known_count.map(|count| count as u64),
        truncated,
        coverage: coverage.into(),
        freshness: "current".into(),
        omissions,
    };
    serde_json::to_value(set).unwrap_or_else(|_| json!({"schemaVersion":1,"state":"partial","candidates":[],"candidateCount":0,"truncated":true,"coverage":"partial","freshness":"unknown","omissions":[omission("candidate_serialization_failed",None)]}))
}

fn resolve(
    generation: &GraphGeneration,
    raw: &str,
    limits: Limits,
    context: &RequestContext,
) -> Result<(String, Value), BlueprintError> {
    let query = raw.trim();
    let wanted = norm(query);
    // A file path names the file's own node. Every symbol the file contains also carries that
    // path, so matching on the path alone made each file seed a same-tier ambiguity over all of
    // them (#601). When a file node matches, only file nodes (and exact id matches) stay in the tier.
    let path_query = query.strip_prefix("./").unwrap_or(query).replace('\\', "/");
    let is_path_match = |n: &GraphNode| {
        n.path
            .as_deref()
            .is_some_and(|p| p == query || p == path_query)
    };
    let file_hit = generation
        .nodes
        .iter()
        .any(|n| n.kind == "file" && is_path_match(n));
    let exact: Vec<_> = generation
        .nodes
        .iter()
        .filter(|n| n.id == query || (is_path_match(n) && (!file_hit || n.kind == "file")))
        .collect();
    // Tiers are built lazily: a resolved exact match must not pay for scanning every node's text
    // in the folded and fuzzy tiers (#601: impact on a large graph spent its deadline here).
    for tier in ["exact", "case_folded", "fuzzy"] {
        check(context)?;
        let mut matches: Vec<&GraphNode> = match tier {
            "exact" => exact.clone(),
            "case_folded" => generation
                .nodes
                .iter()
                .filter(|n| {
                    n.id != query
                        && (norm(&n.id) == wanted
                            || n.path.as_deref().is_some_and(|p| norm(p) == wanted)
                            || text(n).iter().any(|v| norm(v) == wanted))
                })
                .collect(),
            _ if wanted.is_empty() => Vec::new(),
            _ => generation
                .nodes
                .iter()
                .filter(|n| n.id != query && text(n).iter().any(|v| norm(v).contains(&wanted)))
                .collect(),
        };
        matches.sort_by(|a, b| a.id.cmp(&b.id));
        if matches.is_empty() {
            continue;
        }
        let total_matches = matches.len();
        let ambiguous = total_matches > 1;
        let limited: Vec<_> = matches.into_iter().take(limits.seeds.max(1)).collect();
        let candidates: Vec<Value> = limited.iter().map(|n| node_value(n)).collect();
        if ambiguous {
            return Ok((
                String::new(),
                json!({"state":"ambiguous","resolutionTier":tier,"requested":query,"resolved":Value::Null,"candidates":candidates,"candidateCount":candidates.len(),"ambiguous":true,"omissions":[omission("same_tier_ambiguity",Some(total_matches.saturating_sub(limits.seeds)))]}),
            ));
        }
        let state = if tier == "fuzzy" {
            "low_confidence"
        } else {
            "resolved"
        };
        return Ok((
            if state == "resolved" {
                limited[0].id.clone()
            } else {
                String::new()
            },
            json!({"state":state,"resolutionTier":tier,"requested":query,"resolved":if state == "resolved" { node_value(limited[0]) } else { Value::Null },"candidates":candidates,"candidateCount":1,"ambiguous":false,"omissions":if state == "low_confidence" { vec![omission("low_confidence_resolution",None)] } else { vec![] }}),
        ));
    }
    Ok((
        String::new(),
        json!({"state":"unresolved","resolutionTier":"unresolved","requested":query,"resolved":Value::Null,"candidates":[],"candidateCount":0,"ambiguous":false,"omissions":[omission("no_match",None)]}),
    ))
}

/// Anchor an architecture request given as a sentence. The whole sentence names no node, so each
/// word of at least four characters (at most eight) is resolved on its own, exact tiers only. The
/// request anchors only when the words that resolve all resolve to the same one node; two
/// different nodes, or none, leave the request unanchored rather than guessed.
fn resolve_by_terms(
    generation: &GraphGeneration,
    task: &str,
    limits: Limits,
    context: &RequestContext,
) -> Result<Option<(String, Value)>, BlueprintError> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut hits: Vec<(String, String, Value)> = Vec::new();
    let words = task
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':')))
        .filter(|word| word.len() >= 4 && seen.insert((*word).to_owned()))
        .take(8);
    for word in words {
        let (id, resolution) = resolve(generation, word, limits, context)?;
        let tier = resolution
            .get("resolutionTier")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !id.is_empty() && tier != "fuzzy" {
            hits.push((word.to_owned(), id, resolution));
        }
    }
    let distinct: BTreeSet<&str> = hits.iter().map(|(_, id, _)| id.as_str()).collect();
    if distinct.len() != 1 {
        return Ok(None);
    }
    let (word, id, mut resolution) = hits.remove(0);
    if let Value::Object(map) = &mut resolution {
        map.insert("requested".into(), json!(task));
        map.insert("matchedTerm".into(), json!(word));
        map.insert("resolutionBasis".into(), json!("task_term"));
    }
    Ok(Some((id, resolution)))
}

fn adjacent<'a>(
    generation: &'a GraphGeneration,
    root: &str,
    direction: &str,
    limits: Limits,
    context: &RequestContext,
) -> AdjacentResult<'a> {
    let mut seen = BTreeSet::from([root.to_owned()]);
    let mut frontier = vec![root.to_owned()];
    let mut depths = BTreeMap::from([(root.to_owned(), 0usize)]);
    let mut edges = Vec::new();
    // An edge met from its source at one depth is met again from its target at
    // the next; it is one edge, listed and counted once.
    let mut edge_ids: HashSet<&str> = HashSet::new();
    let mut omissions = Vec::new();
    let mut bytes = 0usize;
    for depth in 0..limits.depth {
        check(context)?;
        let mut next = Vec::new();
        let mut acquired = 0usize;
        // Membership in the frontier is a hash lookup, not a scan of the frontier per edge: the
        // scan made each depth O(edges x frontier), which exceeded impact's deadline on a large
        // graph (#601).
        let frontier_set: HashSet<&str> = frontier.iter().map(String::as_str).collect();
        for edge in &generation.edges {
            let out = direction != "in" && frontier_set.contains(edge.source.as_str());
            // BM04: a `target: None` edge (dynamic dispatch/reflection/unresolved
            // call) must still be carried into the frontier for classification
            // rather than dropped here. When walking "in"/"both" we cannot
            // confirm a targetless edge points at a frontier member, but an
            // edge whose *source* is already in the frontier is a real,
            // observed unresolved-dynamic-surface attached to that frontier
            // node, so it is admitted rather than silently filtered.
            let incoming = direction != "out"
                && (edge
                    .target
                    .as_ref()
                    .is_some_and(|target| frontier_set.contains(target.as_str()))
                    || (edge.target.is_none() && frontier_set.contains(edge.source.as_str())));
            if !out && !incoming || edge_ids.contains(edge.id.as_str()) {
                continue;
            }
            // `next_target` is the node this edge would extend the frontier
            // to, when resolvable. A `None` here (unresolved/targetless edge)
            // is not a reason to discard the edge: it is admitted into
            // `edges` below (bounded exactly like every other edge) so the
            // caller can classify it, it just cannot grow the BFS frontier.
            let next_target: Option<String> = if out {
                edge.target.clone()
            } else {
                Some(edge.source.clone())
            };
            if acquired >= limits.fanout {
                omissions.push(omission("fanout_ceiling", Some(1)));
                break;
            }
            if edges.len() >= limits.edges {
                omissions.push(omission(
                    "edge_ceiling",
                    Some(generation.edges.len().saturating_sub(edges.len())),
                ));
                break;
            }
            if let Some(target) = &next_target {
                if seen.len() >= limits.nodes && !seen.contains(target) {
                    omissions.push(omission("node_ceiling", Some(1)));
                    break;
                }
            }
            let edge_bytes = serde_json::to_vec(edge)
                .map(|v| v.len())
                .unwrap_or(limits.bytes);
            if bytes.saturating_add(edge_bytes) > limits.bytes {
                omissions.push(omission("byte_ceiling", Some(1)));
                break;
            }
            bytes = bytes.saturating_add(edge_bytes);
            acquired += 1;
            edge_ids.insert(edge.id.as_str());
            edges.push(edge);
            if let Some(target) = next_target {
                if seen.insert(target.clone()) {
                    depths.insert(target.clone(), depth + 1);
                    next.push(target);
                }
            }
        }
        drop(frontier_set);
        frontier = next;
        if frontier.is_empty() {
            break;
        }
    }
    if edges.len() >= limits.edges {
        omissions.push(omission(
            "edge_ceiling",
            Some(edges.len().saturating_sub(limits.edges) + 1),
        ));
    }
    Ok((seen, edges, depths, omissions))
}

/// Builds the edge candidate `Value` shape [`recall_circuit::make_path`] and
/// [`crate::evidence_authority::semantic_authority_rank_for_fact`] expect: a
/// top-level `confidenceTier` (native `GraphEdge` carries it only inside
/// `evidence`, mirroring how the Impact-frontier classifier above already
/// reads it) alongside `id`/`source`/`target`/`evidence` passthrough.
fn edge_ranking_value(edge: &GraphEdge) -> Value {
    let tier = edge
        .evidence
        .iter()
        .find_map(|e| e.get("confidenceTier").and_then(Value::as_str));
    json!({
        "id": edge.id,
        "source": edge.source,
        "target": edge.target,
        "confidenceTier": tier,
        "evidence": edge.evidence,
    })
}

/// Record a ceiling once, adding what later hits of it drop.
fn note_ceiling(omissions: &mut Vec<Value>, reason: &str, count: Option<usize>) {
    match omissions.iter_mut().find(|item| item["reason"] == reason) {
        Some(item) => {
            if let (Some(known), Some(more)) = (item["count"].as_u64(), count) {
                item["count"] = json!(known + more as u64);
            }
        }
        None => omissions.push(omission(reason, count)),
    }
}

/// The shortest `from -> to` path, visiting each node once and so spending no
/// edge budget: the enumeration below can run out before it reaches the one
/// child that leads to `to`.
fn shortest_path<'a>(
    by_source: &BTreeMap<&str, Vec<&'a GraphEdge>>,
    from: &str,
    to: &str,
    limits: Limits,
    context: &RequestContext,
) -> Result<Option<Path<'a>>, BlueprintError> {
    let mut reached_by: HashMap<String, &'a GraphEdge> = HashMap::new();
    let mut queue = VecDeque::from([(from.to_owned(), 0usize)]);
    while let Some((node, hops)) = queue.pop_front() {
        check(context)?;
        if node == to {
            let mut node_ids = vec![node];
            let mut edges = Vec::new();
            let mut at = to;
            while at != from {
                let Some(&edge) = reached_by.get(at) else {
                    break;
                };
                edges.push(edge);
                at = edge.source.as_str();
                node_ids.push(at.to_owned());
            }
            node_ids.reverse();
            edges.reverse();
            return Ok(Some((node_ids, edges)));
        }
        if hops >= limits.path_len || hops + 1 >= limits.nodes || hops >= limits.edges {
            continue;
        }
        let targeted = by_source
            .get(node.as_str())
            .into_iter()
            .flatten()
            .filter_map(|&edge| edge.target.as_ref().map(|next| (edge, next)));
        for (edge, next) in targeted.take(limits.fanout) {
            if next != from && !reached_by.contains_key(next) {
                reached_by.insert(next.clone(), edge);
                queue.push_back((next.clone(), hops + 1));
            }
        }
    }
    Ok(None)
}

/// Bounded enumeration of alternative `from -> to` paths, mirroring the
/// bound discipline of `blueprint/src/graph/recall-circuit.mjs`'s BFS
/// (node/edge/fanout/path-length/path-count ceilings, each receipted as a
/// typed omission) but targeted at a fixed destination instead of open
/// frontier exploration, so more than the single BFS-first path can be
/// collected and ranked. The shortest path is found first, then the search is
/// breadth-first, so the shared edge budget is spent on short paths before long
/// ones. `from == to` matches immediately with an empty
/// edge list, exactly like the prior single-path BFS.
fn enumerate_paths<'a>(
    generation: &'a GraphGeneration,
    from: &str,
    to: &str,
    limits: Limits,
    context: &RequestContext,
) -> PathsResult<'a> {
    let mut omissions = Vec::new();
    let mut results: Vec<(Vec<String>, Vec<&GraphEdge>)> = Vec::new();

    let mut by_source: BTreeMap<&str, Vec<&GraphEdge>> = BTreeMap::new();
    for edge in &generation.edges {
        by_source
            .entry(edge.source.as_str())
            .or_default()
            .push(edge);
    }
    for edges in by_source.values_mut() {
        edges.sort_by(|a, b| a.id.cmp(&b.id));
    }

    struct Frame<'a> {
        node: String,
        node_ids: Vec<String>,
        edge_ids: Vec<&'a GraphEdge>,
        visited: BTreeSet<String>,
    }
    let max_paths = limits.paths.max(1);
    results.extend(shortest_path(&by_source, from, to, limits, context)?);
    let mut queue = VecDeque::from([Frame {
        node: from.to_owned(),
        node_ids: vec![from.to_owned()],
        edge_ids: vec![],
        visited: BTreeSet::from([from.to_owned()]),
    }]);
    let mut edge_budget = 0usize;
    while let Some(frame) = queue.pop_front() {
        check(context)?;
        if frame.node == to {
            let listed = results.iter().any(|(_, edges)| {
                edges
                    .iter()
                    .map(|edge| &edge.id)
                    .eq(frame.edge_ids.iter().map(|edge| &edge.id))
            });
            if listed {
                continue;
            }
            if results.len() < max_paths {
                results.push((frame.node_ids.clone(), frame.edge_ids.clone()));
            } else {
                note_ceiling(&mut omissions, "path_ceiling", None);
            }
            continue;
        }
        if frame.edge_ids.len() >= limits.path_len {
            note_ceiling(&mut omissions, "path_length_ceiling", Some(1));
            continue;
        }
        if frame.node_ids.len() >= limits.nodes {
            note_ceiling(&mut omissions, "node_ceiling", Some(1));
            continue;
        }
        let candidates = by_source
            .get(frame.node.as_str())
            .cloned()
            .unwrap_or_default();
        let mut taken = 0usize;
        for edge in candidates {
            if taken >= limits.fanout {
                note_ceiling(&mut omissions, "fanout_ceiling", Some(1));
                break;
            }
            let Some(next) = edge.target.clone() else {
                continue;
            };
            if frame.visited.contains(&next) {
                continue;
            }
            if edge_budget >= limits.edges {
                note_ceiling(&mut omissions, "edge_ceiling", Some(1));
                break;
            }
            edge_budget += 1;
            taken += 1;
            let mut node_ids = frame.node_ids.clone();
            node_ids.push(next.clone());
            let mut edge_ids = frame.edge_ids.clone();
            edge_ids.push(edge);
            let mut visited = frame.visited.clone();
            visited.insert(next.clone());
            queue.push_back(Frame {
                node: next,
                node_ids,
                edge_ids,
                visited,
            });
        }
    }
    Ok((results, omissions))
}

/// Ranks bounded `from -> to` path candidates with the ported non-compensatory
/// `recall_circuit::compare_paths` ordering (BPT-026: semantic authority
/// before resolution specificity before hop count) rather than returning
/// whichever path bounded search happened to enumerate first. Returns the
/// best-ranked `(node_ids, edges)` pair alongside its `AtomicPath` ranking
/// facts (kept only for the caller's own inspection/tests, not serialized
/// into the existing V1 response shape).
fn rank_paths<'a>(
    generation: &GraphGeneration,
    from: &str,
    raw_paths: Vec<(Vec<String>, Vec<&'a GraphEdge>)>,
) -> Option<(Vec<String>, Vec<&'a GraphEdge>, AtomicPath)> {
    if raw_paths.is_empty() {
        return None;
    }
    let node_val_map: HashMap<String, Value> = generation
        .nodes
        .iter()
        .map(|n| (n.id.clone(), node_value(n)))
        .collect();
    let seed = recall_circuit::Seed {
        id: from.to_owned(),
        exactness: 0,
        reason: None,
        evidence: Value::Null,
    };
    let mut best: Option<(Vec<String>, Vec<&GraphEdge>, AtomicPath)> = None;
    for (node_ids, edge_refs) in raw_paths {
        let edge_val_map: HashMap<String, Value> = edge_refs
            .iter()
            .map(|e| (e.id.clone(), edge_ranking_value(e)))
            .collect();
        let edge_ids: Vec<String> = edge_refs.iter().map(|e| e.id.clone()).collect();
        let atomic = recall_circuit::make_path(
            &seed,
            &node_ids,
            &edge_ids,
            &node_val_map,
            &edge_val_map,
            true,
            &generation.generation_id,
        );
        let better = match &best {
            None => true,
            Some((_, _, current)) => {
                recall_circuit::compare_paths(&atomic, current) == Ordering::Less
            }
        };
        if better {
            best = Some((node_ids, edge_refs, atomic));
        }
    }
    best
}

/// Serializes an [`AtomicPath`] into the `AtomicEvidencePath`-shaped JSON
/// legacy `makePath` returns, for embedding in the new `recallCircuit`
/// response field (additive -- see `recall_op` doc comment).
fn atomic_path_value(path: &AtomicPath) -> Value {
    // `nodes`/`edges` are compact identity arrays. Full evidence already lives
    // in `evidenceEnvelope`; duplicating hydrated graph objects here can exceed
    // the bounded 16 KiB production response for even a small repository.
    json!({
        "id": path.id,
        "seedId": path.seed_id,
        "terminalId": path.terminal_id,
        "nodes": path.node_ids,
        "edges": path.edge_ids,
        "nodeIds": path.node_ids,
        "edgeIds": path.edge_ids,
        "minimumEdgeTier": path.minimum_edge_tier,
        "minimumSemanticAuthority": path.minimum_semantic_authority,
        "semanticAuthorityRank": path.semantic_authority_rank,
        "seedExactness": path.seed_exactness,
        "evidenceCoverage": path.evidence_coverage,
        "hopCount": path.hop_count,
        "state": path.state,
        "omissionReasons": path.omission_reasons,
        "evidenceEnvelope": path.evidence_envelope,
    })
}

/// Task used by both the native owner & Recall's seed resolver.
pub(crate) fn recall_task(request: &BlueprintRequest) -> &str {
    let raw = request
        .input
        .get("seed")
        .or_else(|| request.input.get("target"))
        .or_else(|| request.input.get("nodeId"))
        .or_else(|| request.input.get("task"))
        .and_then(Value::as_str)
        .unwrap_or("");
    request
        .input
        .get("task")
        .and_then(Value::as_str)
        .or_else(|| request.input.get("query").and_then(Value::as_str))
        .filter(|task| !task.is_empty())
        .unwrap_or(raw)
}

/// Native, store-driven Recall: BPT-026 non-compensatory path ranking via
/// [`recall_circuit::execute_recall_circuit_with_totals`] over multi-seed
/// resolution ([`recall_circuit::resolve_seeds_native`]) and bounded,
/// policy-selected traversal ([`recall_circuit::select_traversal_policy_native`],
/// [`recall_circuit::traversal_neighbors_native`]) -- the DB-driving gap the
/// `recall_circuit` module doc comment recorded as missing. This crate has
/// no live SQLite handle at this layer (`query.rs` is a projection over an
/// already-loaded [`GraphGeneration`]; see the crate's module doc), so
/// "DB-driving" is re-expressed as in-memory scans over
/// `generation.nodes`/`generation.edges` -- functionally the same
/// seed-resolution/traversal semantics, ported to the storage shape this
/// crate actually has.
///
/// Response shape: the existing V1 fields Expand/Impact/the old shared BFS
/// Recall already produced (`requestedSeed`, `resolution`, `root`,
/// `direction`, `nodes`, `edges`, `depths`, `omissions`, `candidateSet`
/// with `sourceRef`/`sourceHash`-bearing candidates) are preserved exactly,
/// sourced now from the real circuit's reached node/edge set instead of
/// plain single-seed BFS. Two fields are added (never removed/renamed, so
/// existing consumers of the V1 shape are unaffected): `recallCircuit`
/// (paths/state/omissions/policy, mirroring legacy `RecallCircuit`) and
/// `orientation` (mirroring legacy `recallOrientation`'s action/reason
/// verdict). The freshness owner supplies `staleSourcePaths` or
/// `staleWholeGeneration`; these annotate sealed graph evidence without
/// excluding it. Explicit requested-generation mismatch remains fail-closed.
fn recall_op(
    generation: &GraphGeneration,
    request: &BlueprintRequest,
    context: &RequestContext,
    limits: Limits,
    dense: Option<DenseTaskResult>,
) -> Result<Value, BlueprintError> {
    let raw = request
        .input
        .get("seed")
        .or_else(|| request.input.get("target"))
        .or_else(|| request.input.get("nodeId"))
        .or_else(|| request.input.get("task"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let task_text = request
        .input
        .get("task")
        .and_then(Value::as_str)
        .or_else(|| request.input.get("query").and_then(Value::as_str))
        .filter(|t| !t.is_empty())
        .unwrap_or(raw);
    let mut seed_ids: Vec<String> = request
        .input
        .get("seedIds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    if seed_ids.is_empty() && !raw.is_empty() {
        seed_ids.push(raw.to_owned());
    }
    let anchors: Vec<String> = request
        .input
        .get("anchors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();

    check(context)?;
    let dense = dense.unwrap_or_else(|| {
        hybrid_task::request_dense(
            Arc::new(generation.clone()),
            Some(task_text.to_owned()),
            context.bounds.max_candidates,
            context,
        )
    });
    let mut dense_omissions = dense.omission_values();
    let rank_limit = context.bounds.max_candidates.max(limits.seeds);
    let bm25 = ranked_task_seeds(generation, task_text, rank_limit).unwrap_or_default();
    let hybrid = !dense.ranked_ids.is_empty() && dense.omissions.is_empty();
    let ranked = if hybrid {
        let ids = hybrid_task::fuse_task_ranks(
            &bm25.iter().map(|node| node.id.clone()).collect::<Vec<_>>(),
            &dense.ranked_ids,
            limits.seeds,
        );
        let by_id: HashMap<&str, &GraphNode> = generation
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect();
        ids.iter()
            .filter_map(|id| by_id.get(id.as_str()).copied())
            .collect()
    } else {
        bm25
    };
    let resolution = recall_circuit::resolve_seeds_native_task_ranked(
        &generation.nodes,
        &seed_ids,
        &anchors,
        task_text,
        limits.seeds,
        true,
        if ranked.is_empty() {
            None
        } else {
            Some(ranked)
        },
        if hybrid { "hybrid_task" } else { "bm25_task" },
    );

    if resolution.seeds.is_empty() {
        let state: &str = if resolution.state == "ambiguous" {
            "ambiguous"
        } else {
            "unresolved"
        };
        let mut omissions = vec![omission("seed_unresolved", None)];
        omissions.append(&mut dense_omissions);
        if let Some(reason) = resolution.json.get("reason").and_then(Value::as_str) {
            omissions.push(omission(reason, None));
        }
        let set = candidate_set(state, std::iter::empty(), Some(0), true, omissions.clone());
        return Ok(envelope(
            request,
            &generation.generation_id,
            state,
            Map::from_iter([
                ("requestedSeed".into(), json!(raw)),
                ("resolution".into(), resolution.json),
                ("nodes".into(), json!([])),
                ("edges".into(), json!([])),
                ("depths".into(), json!({})),
                ("omissions".into(), json!(omissions)),
                ("candidateSet".into(), set),
                (
                    "recallCircuit".into(),
                    json!({"schemaVersion":1,"kind":"RecallCircuit","generationId":generation.generation_id,"paths":[],"state": if state=="ambiguous" {"ambiguous"} else {"abstained"},"omissions":[{"reason":"no_seeds_resolved"}]}),
                ),
                (
                    "orientation".into(),
                    json!({"action":"noop","reasonCode":"no_candidates","reason":"Recall resolved no evidence paths for this task."}),
                ),
            ]),
        ));
    }

    let requested_policy = request.input.get("policy").and_then(Value::as_str);
    let max_hops = request
        .input
        .get("maxHops")
        .and_then(Value::as_u64)
        .map(|v| v as usize);
    let (policy, mut policy_omissions) = match recall_circuit::select_traversal_policy_native(
        task_text,
        requested_policy,
        max_hops,
        Some(limits.seeds),
        Some(limits.paths),
        Some(limits.nodes),
        Some(limits.edges),
    ) {
        Ok(p) => (p, Vec::new()),
        Err(_) => {
            // Unknown explicit `policy` family: fall back to `explore.both`
            // (task-text auto-detection is skipped here since the caller
            // explicitly asked for a family and got it wrong -- silently
            // reinterpreting the task text as if no family were requested
            // could surprise them with an unrelated family).
            let fallback = recall_circuit::select_traversal_policy_native(
                task_text,
                Some("explore.both"),
                max_hops,
                Some(limits.seeds),
                Some(limits.paths),
                Some(limits.nodes),
                Some(limits.edges),
            )
            .unwrap_or_default();
            (fallback, vec![omission("unknown_traversal_policy", None)])
        }
    };

    // Compatibility floor: the pre-circuit V1 Recall (shared BFS with
    // Expand/Impact) used the generic request-level `maxDepth` (default 3
    // via `Limits`), not a traversal-policy family's own (often shallower,
    // e.g. `explore.both`'s 2) hop cap. When the caller did not explicitly
    // request a policy family, never let auto-selection regress reachable
    // depth below that existing default -- an explicitly requested family
    // is still honored exactly (its cap is a deliberate choice, not a
    // regression to protect against).
    let mut policy = policy;
    if requested_policy.is_none() {
        policy.max_hops = policy.max_hops.max(limits.depth);
    }

    let kinds = recall_circuit::policy_kinds(&policy.family);
    let seed_id_list: Vec<String> = resolution.seeds.iter().map(|s| s.id.clone()).collect();
    check(context)?;
    let frontier = recall_circuit::traversal_neighbors_native(
        &generation.edges,
        &seed_id_list,
        &policy.direction,
        policy.max_hops,
        kinds,
    );
    let total_seen = frontier.seen_nodes.len();
    let total_edges = frontier.edge_rows.len();
    let allowed_nodes: BTreeSet<String> = frontier
        .seen_nodes
        .iter()
        .take(policy.max_nodes)
        .cloned()
        .collect();
    let edge_rows: Vec<GraphEdge> = frontier
        .edge_rows
        .into_iter()
        .filter(|e| {
            allowed_nodes.contains(&e.source)
                && e.target
                    .as_deref()
                    .is_some_and(|t| allowed_nodes.contains(t))
        })
        .take(policy.max_edges)
        .collect();

    let nodes_by_id = node_map(generation);
    let node_val_map: HashMap<String, Value> = allowed_nodes
        .iter()
        .filter_map(|id| {
            nodes_by_id
                .get(id.as_str())
                .map(|n| (id.clone(), node_value(n)))
        })
        .collect();
    let edge_values: Vec<Value> = edge_rows.iter().map(edge_ranking_value).collect();
    let graph = recall_circuit::RecallGraph {
        nodes: node_val_map,
        edges: edge_values,
    };

    check(context)?;
    let mut circuit = recall_circuit::execute_recall_circuit_with_totals(
        &graph,
        &resolution.seeds,
        &policy,
        &generation.generation_id,
        total_seen,
        total_edges,
    );
    circuit.omissions.append(&mut policy_omissions);
    circuit.omissions.append(&mut dense_omissions);

    // Stale-source annotations preserve access to the sealed graph.
    let stale_paths: BTreeSet<String> = request
        .input
        .get("staleSourcePaths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .map(|p| p.replace('\\', "/"))
        .collect();
    let whole_generation_stale = request
        .input
        .get("staleWholeGeneration")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let is_stale = |node_ids: &[String]| -> bool {
        if whole_generation_stale {
            return true;
        }
        if stale_paths.is_empty() {
            return false;
        }
        node_ids.iter().any(|id| {
            graph
                .nodes
                .get(id)
                .and_then(|n| n.get("path"))
                .and_then(Value::as_str)
                .is_some_and(|p| stale_paths.contains(&p.replace('\\', "/")))
        })
    };
    let stale_path_count = circuit
        .paths
        .iter()
        .filter(|path| is_stale(&path.node_ids))
        .count();
    if stale_path_count > 0 || whole_generation_stale {
        circuit.omissions.push(json!({"reason":"stale_source_observed","lane":"evidence_path","count":stale_path_count}));
    }

    // Preserve the existing V1 fields (`nodes`/`edges`/`depths`/
    // `candidateSet`) sourced from the graph the circuit actually reached. A
    // node that appears via a stale path remains reachable structurally, so it
    // is still included in the graph projection and candidate set.
    // Traversal order, seeds first: the candidate bound must not cut what was
    // asked for in favour of neighbours whose ids sort earlier.
    let candidate_ids: Vec<String> = frontier
        .seen_nodes
        .iter()
        .take(policy.max_nodes)
        .cloned()
        .collect();
    let candidate_nodes: Vec<&GraphNode> = candidate_ids
        .iter()
        .filter_map(|id| nodes_by_id.get(id.as_str()).copied())
        .collect();
    let filtered_candidate_nodes: Vec<&GraphNode> = candidate_nodes;
    // The request's candidate bound gates the emitted set itself: a wide
    // traversal legitimately reaches more nodes than maxCandidates, and an
    // oversized candidateSet makes the federation client reject the whole
    // response. `totalKnownCount`/`truncated` keep the cut honest.
    let emitted_candidates: Vec<&GraphNode> = filtered_candidate_nodes
        .iter()
        .copied()
        .take(limits.candidates.max(1))
        .collect();
    let candidates_truncated = emitted_candidates.len() < filtered_candidate_nodes.len();
    let mut candidate_omissions = circuit.omissions.clone();
    let mut set = candidate_set(
        "complete",
        emitted_candidates,
        Some(candidate_ids.len()),
        candidates_truncated || !candidate_omissions.is_empty(),
        std::mem::take(&mut candidate_omissions),
    );
    if whole_generation_stale || !stale_paths.is_empty() {
        if let Some(set_object) = set.as_object_mut() {
            set_object.insert("freshness".into(), json!("stale"));
            if let Some(candidates) = set_object
                .get_mut("candidates")
                .and_then(Value::as_array_mut)
            {
                for candidate in candidates {
                    let stale_candidate = whole_generation_stale
                        || candidate
                            .get("sourceRef")
                            .and_then(Value::as_str)
                            .is_some_and(|path| stale_paths.contains(path));
                    if stale_candidate {
                        if let Some(candidate) = candidate.as_object_mut() {
                            candidate.insert("freshnessClass".into(), json!("stale"));
                        }
                    }
                }
            }
        }
    }

    let values: Vec<Value> = allowed_nodes
        .iter()
        .filter_map(|id| nodes_by_id.get(id.as_str()).map(|n| node_value(n)))
        .take(limits.nodes)
        .collect();
    let edges_json: Vec<Value> = edge_rows.iter().map(edge_value).collect();

    // Simple BFS-depth accounting over the reached edge set, for the
    // `depths` field the pre-existing V1 shape carries (hop distance from
    // the nearest seed) -- presentational/inspectable only, never fed back
    // into `compare_paths` ranking (BPT-026).
    let mut depths: BTreeMap<String, usize> =
        seed_id_list.iter().map(|s| (s.clone(), 0usize)).collect();
    {
        let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
        for e in &edge_rows {
            adjacency
                .entry(e.source.as_str())
                .or_default()
                .push(e.target.as_deref().unwrap_or(""));
            if let Some(t) = e.target.as_deref() {
                adjacency.entry(t).or_default().push(e.source.as_str());
            }
        }
        let mut frontier: Vec<String> = seed_id_list.clone();
        for depth in 1..=policy.max_hops {
            let mut next = Vec::new();
            for node in &frontier {
                for neighbor in adjacency.get(node.as_str()).into_iter().flatten() {
                    if !neighbor.is_empty() && !depths.contains_key(*neighbor) {
                        depths.insert((*neighbor).to_owned(), depth);
                        next.push((*neighbor).to_owned());
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            frontier = next;
        }
    }

    let state = set
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("partial")
        .to_owned();
    let candidate_count = set
        .get("candidateCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    // Keep ranked prefix within its share of bounded response. Remaining V1
    // projections (nodes, edges, candidates, receipts) need room in same frame.
    let path_budget = limits.bytes / 3;
    let mut path_bytes = 0usize;
    let mut circuit_paths_json = Vec::new();
    for path in &circuit.paths {
        let mut value = atomic_path_value(path);
        if whole_generation_stale || is_stale(&path.node_ids) {
            if let Some(object) = value.as_object_mut() {
                object.insert("freshness".into(), json!("stale"));
            }
        }
        let encoded = serde_json::to_vec(&value)
            .map(|bytes| bytes.len())
            .unwrap_or(path_budget);
        if path_bytes.saturating_add(encoded) > path_budget {
            break;
        }
        path_bytes = path_bytes.saturating_add(encoded);
        circuit_paths_json.push(value);
    }
    let omitted_paths = circuit.paths.len().saturating_sub(circuit_paths_json.len());
    if omitted_paths > 0 {
        circuit
            .omissions
            .push(omission("byte_ceiling", Some(omitted_paths)));
        circuit.state = "partial";
    }
    let path_count = circuit_paths_json.len();
    let mut recall_circuit_json = json!({
        "schemaVersion": 1, "kind": "RecallCircuit", "id": circuit.id, "generationId": circuit.generation_id,
        "policy": circuit.policy_family, "paths": circuit_paths_json, "omissions": circuit.omissions, "state": circuit.state,
        "seeds": resolution.seeds.iter().map(|s| json!({"id": s.id, "exactness": s.exactness, "reason": s.reason, "evidence": s.evidence})).collect::<Vec<_>>(),
    });
    if whole_generation_stale || !stale_paths.is_empty() {
        recall_circuit_json["freshness"] = json!("stale");
    }

    // Orientation, mirroring legacy `recallOrientation`'s decision order:
    // whole-generation suppression blocks, partial suppression continues
    // (admitted but incomplete), zero evidence is a noop, otherwise allow.
    let (action, reason_code, reason_text) = if whole_generation_stale {
        ("block", "stale_generation_withheld", "Stale-source enumeration is incomplete; source-backed rows remain available with stale freshness.")
    } else if !stale_paths.is_empty() {
        ("continue", "recalled_stale", "Recall served under a generation that predates current worktree changes; stale sources are marked on the receipt.")
    } else if candidate_count == 0 && path_count == 0 {
        (
            "noop",
            "no_candidates",
            "Recall resolved no evidence paths for this task.",
        )
    } else {
        (
            "allow",
            "recalled",
            "Recall served from the sealed generation.",
        )
    };
    let orientation = json!({
        "action": action, "reasonCode": reason_code, "reason": reason_text,
        "evidence": {"candidateCount": candidate_count, "evidencePathCount": path_count, "recallCircuitState": circuit.state},
        "omissions": circuit.omissions,
    });

    let mut result = envelope(
        request,
        &generation.generation_id,
        &state,
        Map::from_iter([
            ("requestedSeed".into(), json!(raw)),
            ("resolution".into(), resolution.json),
            (
                "root".into(),
                json!(seed_id_list.first().cloned().unwrap_or_default()),
            ),
            ("direction".into(), json!(policy.direction)),
            ("nodes".into(), json!(values)),
            ("edges".into(), json!(edges_json)),
            ("depths".into(), json!(depths)),
            ("impact".into(), json!([])),
            ("omissions".into(), json!(circuit.omissions)),
            ("candidateSet".into(), set),
            ("recallCircuit".into(), recall_circuit_json),
            ("orientation".into(), orientation),
        ]),
    );
    if whole_generation_stale || !stale_paths.is_empty() {
        result["freshness"] = json!("stale");
    }
    fit_envelope_bytes(&mut result, limits.bytes, request);
    Ok(result)
}

/// Shrink a response envelope until the wrapped `BlueprintResponse` fits the
/// request's byte bound. A wide traversal can fill the bound with
/// presentational nodes/edges/depths/paths before candidates are reached, so
/// the largest array anywhere in the envelope is halved each pass and every
/// cut is recorded as a `byte_ceiling` omission keyed by JSON path. Candidate
/// payloads (`candidateSet.candidates`) shrink last so delivered evidence
/// survives as long as possible; the `omissions` receipt array itself is
/// never cut.
/// Re-fit a query envelope after the engine appends receipts to it
/// (`freshnessReceipt`, `sourceObservation`), so the final response — not
/// just the query body — stays within the request's byte bound.
pub(crate) fn fit_to_request_bounds(
    result: &mut Value,
    request: &BlueprintRequest,
    context: &RequestContext,
) {
    fit_envelope_bytes(result, Limits::from(request, context).bytes, request);
}

/// Lists of a frontier answer (`impact`, `expand`) that a continuation cursor pages through.
const PAGED_FIELDS: [&str; 3] = ["nodes", "edges", "impact"];

fn page_key(result: &Value) -> String {
    format!(
        "{}|{}",
        result
            .get("requestedSeed")
            .and_then(Value::as_str)
            .unwrap_or(""),
        result.get("root").and_then(Value::as_str).unwrap_or("")
    )
}

fn page_cursor(
    generation_id: &str,
    method: &str,
    key: &str,
    offsets: &BTreeMap<String, usize>,
) -> String {
    let payload = json!({
        "view": "page",
        "method": method,
        "generationId": generation_id,
        "key": key,
        "offsets": offsets,
    });
    crate::architecture_views::base64url_encode(
        serde_json::to_string(&payload)
            .unwrap_or_default()
            .as_bytes(),
    )
}

fn decode_page_cursor(
    cursor: &str,
    generation_id: &str,
    method: &str,
    key: &str,
) -> Result<BTreeMap<String, usize>, BlueprintError> {
    let invalid = || {
        BlueprintError::new(
            "cursor_invalid",
            "Cursor is malformed or does not match this query and generation.",
        )
    };
    let bytes = crate::architecture_views::base64url_decode(cursor).ok_or_else(invalid)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let valid = value.get("view").and_then(Value::as_str) == Some("page")
        && value.get("method").and_then(Value::as_str) == Some(method)
        && value.get("generationId").and_then(Value::as_str) == Some(generation_id)
        && value.get("key").and_then(Value::as_str) == Some(key);
    if !valid {
        return Err(invalid());
    }
    let offsets = value
        .get("offsets")
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    let mut parsed = BTreeMap::new();
    for field in PAGED_FIELDS {
        let offset = offsets.get(field).and_then(Value::as_u64).unwrap_or(0);
        parsed.insert(field.to_owned(), offset as usize);
    }
    Ok(parsed)
}

/// Page a frontier answer (#601) and attach what the caller adds to every page. This is the only
/// place a paged list is cut: the page is fitted, `attach` adds the engine's receipts, and while
/// those do not fit the bound a shorter page is cut from the same full lists, so `nextCursor`
/// always resumes after the last item actually sent. The last resort (`fit_any_result`) then sees
/// either a page within the bound or a one-item-per-list page, whose lists it cannot shorten.
///
/// `paging_request` is `request` with its byte bound lowered by the receipt reserve.
pub(crate) fn deliver_page(
    result: &mut Value,
    paging_request: &BlueprintRequest,
    request: &BlueprintRequest,
    context: &RequestContext,
    generation_id: &str,
    mut attach: impl FnMut(&mut Value) -> Result<(), BlueprintError>,
) -> Result<(), BlueprintError> {
    let full = std::mem::take(result);
    let ceiling = Limits::from(paging_request, context)
        .bytes
        .saturating_sub(envelope_wrapper_bytes(paging_request));
    let mut carried = 0usize;
    for attempt in 1..=PAGE_ATTEMPTS {
        let mut page = full.clone();
        page_envelope(&mut page, paging_request, context, generation_id, carried)?;
        let cut = serialized_len(&page);
        attach(&mut page)?;
        let excess = cut_receipts(&mut page, request, context);
        *result = page;
        if excess == 0 {
            break;
        }
        // The next page must be `excess` shorter than this one was, not than the room it was given:
        // a page rarely fills its room. The last attempt asks for the shortest page there is.
        carried = if attempt + 1 == PAGE_ATTEMPTS {
            usize::MAX
        } else {
            ceiling.saturating_sub(cut.saturating_sub(excess))
        };
    }
    fit_shortest_page(result, request, context);
    Ok(())
}

/// `deliver_page` for an answer whose producer cuts its own list and sets its own cursor (search,
/// traverse, architecture flows): while the answer and its receipts do not fit, `produce` is asked
/// for a page of fewer items. An answer with no such list is attached and fitted as before.
pub(crate) fn deliver_cursor_page(
    result: &mut Value,
    request: &BlueprintRequest,
    context: &RequestContext,
    mut attach: impl FnMut(&mut Value) -> Result<(), BlueprintError>,
    mut produce: impl FnMut(&BlueprintRequest) -> Result<Value, BlueprintError>,
) -> Result<(), BlueprintError> {
    let mut page_request = request.clone();
    loop {
        attach(result)?;
        if cursor_lists(request).is_empty() {
            break;
        }
        let excess = cut_receipts(result, request, context);
        if excess == 0 {
            break;
        }
        let Some(shorter) = shorter_page(&page_request, result, excess) else {
            break;
        };
        page_request = shorter;
        *result = produce(&page_request)?;
    }
    fit_shortest_page(result, request, context);
    Ok(())
}

/// The lists of an answer that a cursor or offset resumes. Only the code that sets that cursor may
/// shorten them; every other byte fit leaves them alone.
fn cursor_lists(request: &BlueprintRequest) -> &'static [&'static str] {
    match request.method {
        Operation::Impact | Operation::Expand => &["nodes", "edges", "impact", "depths"],
        Operation::Search => &["candidates"],
        Operation::Traverse => &["nodes", "edges", "impacted", "path", "examples"],
        Operation::Architecture
            if request.input.get("view").and_then(Value::as_str) == Some("flows") =>
        {
            &["flows"]
        }
        _ => &[],
    }
}

/// Cut what is not paged until the answer fits with room for timing. Returns the bytes still over.
fn cut_receipts(result: &mut Value, request: &BlueprintRequest, context: &RequestContext) -> usize {
    let budget = Limits::from(request, context).bytes;
    let ceiling = budget.saturating_sub(envelope_wrapper_bytes(request));
    let over = |result: &Value| {
        serialized_len(result)
            .saturating_add(TIMING_RECEIPT_BYTES)
            .saturating_sub(ceiling)
    };
    if over(&*result) > 0 {
        fit_to_byte_ceiling(result, budget.saturating_sub(TIMING_RECEIPT_BYTES), request);
    }
    over(&*result)
}

/// The last resort for a page that cannot get shorter: what is not paged loses its last entries too.
fn fit_shortest_page(result: &mut Value, request: &BlueprintRequest, context: &RequestContext) {
    fit_any_result(result, request, context);
    if !cursor_lists(request).is_empty() && cut_receipts(result, request, context) > 0 {
        let budget = Limits::from(request, context).bytes;
        cut_collections(
            result,
            budget.saturating_sub(TIMING_RECEIPT_BYTES),
            request,
            1,
        );
    }
}

/// The request for a page about `excess` bytes shorter than `result`; `None` once it holds one item.
fn shorter_page(
    request: &BlueprintRequest,
    result: &Value,
    excess: usize,
) -> Option<BlueprintRequest> {
    let knob = match request.method {
        Operation::Search => "maxCandidates",
        Operation::Traverse => "pageRows",
        Operation::Architecture => "maxFlows",
        _ => return None,
    };
    let sizes: Vec<usize> = cursor_lists(request)
        .iter()
        .filter_map(|field| result.get(field).and_then(Value::as_array))
        .flatten()
        .map(serialized_len)
        .collect();
    if sizes.len() <= 1 {
        return None;
    }
    let average = (sizes.iter().sum::<usize>() / sizes.len()).max(1);
    let keep = sizes
        .len()
        .saturating_sub(excess.div_ceil(average))
        .clamp(1, sizes.len() - 1);
    let mut shorter = request.clone();
    shorter.input[knob] = json!(keep);
    Some(shorter)
}

/// Pages tried before the receipts themselves are cut.
const PAGE_ATTEMPTS: usize = 4;
/// Room for the `timing` receipt, which is attached after the page is delivered.
const TIMING_RECEIPT_BYTES: usize = 320;

fn serialized_len(value: &Value) -> usize {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX)
}

/// The paged lists of one answer, cut off at the request's cursor.
struct PageFrame<'a> {
    method: &'a str,
    key: String,
    generation_id: &'a str,
    paged: bool,
    start: BTreeMap<String, usize>,
    totals: Map<String, Value>,
    rest: Vec<(&'static str, Vec<Value>)>,
    depths: Option<Value>,
}

impl PageFrame<'_> {
    /// `base` with the first `take[i]` remaining items of list `i`, and the cursor that resumes
    /// after exactly those.
    fn assemble(&self, base: &Value, take: &[usize]) -> Value {
        let mut page = base.clone();
        let mut offsets = self.start.clone();
        let mut more = false;
        for ((field, items), &count) in self.rest.iter().zip(take) {
            page[*field] = Value::Array(items.iter().take(count).cloned().collect());
            more |= count < items.len();
            *offsets.entry((*field).to_owned()).or_insert(0) += count;
        }
        if let Some(Value::Object(all)) = &self.depths {
            let kept: HashSet<&str> = page
                .get("nodes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|node| node.get("id").and_then(Value::as_str))
                .collect();
            let depths: Map<String, Value> = all
                .iter()
                .filter(|(id, _)| kept.contains(id.as_str()))
                .map(|(id, depth)| (id.clone(), depth.clone()))
                .collect();
            page["depths"] = Value::Object(depths);
        }
        if more || self.paged {
            page["truncated"] = json!(more);
            page["nextCursor"] = if more {
                json!(page_cursor(
                    self.generation_id,
                    self.method,
                    &self.key,
                    &offsets
                ))
            } else {
                Value::Null
            };
            page["page"] = json!({"offsets": offsets, "totals": self.totals});
        }
        if more && page["state"] == "complete" {
            page["state"] = json!("partial");
        }
        page
    }
}

/// One page of a frontier answer. The lists the cursor has already delivered are dropped and the
/// page takes the longest prefix of the rest that fits the request's byte bound less `carried`
/// bytes, always at least one item. An answer with more to give comes
/// back `truncated: true` with a `nextCursor`; the last page has no cursor. The cursor is bound to
/// the generation, the operation and the seed, so it can never resume a different answer; an answer
/// that is not oversized is returned whole and untouched.
fn page_envelope(
    result: &mut Value,
    request: &BlueprintRequest,
    context: &RequestContext,
    generation_id: &str,
    carried: usize,
) -> Result<(), BlueprintError> {
    if !result.is_object() {
        return Ok(());
    }
    if request.input.get("projection").and_then(Value::as_str) == Some("candidates") {
        fit_to_request_bounds(result, request, context);
        return Ok(());
    }
    let method = request.method.as_str();
    let key = page_key(result);
    let mut start = match request.input.get("cursor").and_then(Value::as_str) {
        Some(cursor) => decode_page_cursor(cursor, generation_id, method, &key)?,
        None => PAGED_FIELDS
            .iter()
            .map(|field| ((*field).to_owned(), 0usize))
            .collect(),
    };
    let mut totals = Map::new();
    let mut rest = Vec::new();
    for field in PAGED_FIELDS {
        if let Some(list) = result.get_mut(field).and_then(Value::as_array_mut) {
            totals.insert(field.into(), json!(list.len()));
            let offset = start.get(field).copied().unwrap_or(0).min(list.len());
            list.drain(..offset);
            start.insert(field.to_owned(), offset);
            rest.push((field, std::mem::take(list)));
        }
    }
    let frame = PageFrame {
        method,
        key,
        generation_id,
        paged: request.input.get("cursor").is_some(),
        start,
        totals,
        rest,
        depths: result.get_mut("depths").map(Value::take),
    };
    let budget = Limits::from(request, context).bytes;
    let ceiling = budget.saturating_sub(envelope_wrapper_bytes(request));
    let room = ceiling.saturating_sub(carried);
    // Each item is measured once; `+ 1` is its separating comma.
    let sizes: Vec<Vec<usize>> = frame
        .rest
        .iter()
        .map(|(_, items)| {
            items
                .iter()
                .map(|item| serialized_len(item).saturating_add(1))
                .collect()
        })
        .collect();
    let all: Vec<usize> = sizes.iter().map(Vec::len).collect();
    if sizes.iter().flatten().sum::<usize>() <= room {
        let whole = frame.assemble(result, &all);
        if serialized_len(&whole) <= room {
            *result = whole;
            return Ok(());
        }
    }
    // What is repeated on every page is cut only if the shortest page does not fit, and while
    // there is more to page it leaves half of the page to the paged items.
    let mut floor: Vec<usize> = all.iter().map(|&len| len.min(1)).collect();
    let mut base = result.clone();
    let shortest = serialized_len(&frame.assemble(&base, &floor));
    let repeated = shortest.saturating_sub(serialized_len(&base));
    let half = ceiling / 2;
    let goal = if floor != all && repeated < half {
        half
    } else {
        room.max(half)
    };
    if shortest > goal {
        let fixed = goal.saturating_sub(repeated) + envelope_wrapper_bytes(request);
        fit_envelope_bytes(&mut base, fixed, request);
    }
    let mut page = frame.assemble(&base, &floor);
    // Rather than refuse a page, drop the last entries of what every page repeats.
    let most = room.max(half);
    if serialized_len(&page) > most {
        let fixed = most.saturating_sub(repeated) + envelope_wrapper_bytes(request);
        cut_collections(&mut base, fixed, request, 1);
        page = frame.assemble(&base, &floor);
    }
    // One item in all still moves the cursor on.
    if serialized_len(&page) > most {
        if let Some(first) = floor.iter().position(|&count| count > 0) {
            floor[first + 1..].fill(0);
            page = frame.assemble(&base, &floor);
        }
    }
    if serialized_len(&page) > ceiling {
        // One item of each list is already too much: cut inside the items, or refuse.
        fit_envelope_bytes(&mut page, budget, request);
        let size = serialized_len(&page);
        if size > ceiling {
            return Err(BlueprintError::oversized_by("frontier page", size, ceiling));
        }
        *result = page;
        return Ok(());
    }
    // The order items join the page: always from the list that has used the fewest bytes, so the
    // lists share the page. Then the longest run of that order that fits.
    let mut counts = floor.clone();
    let mut used: Vec<usize> = sizes
        .iter()
        .zip(&floor)
        .map(|(list, &count)| list.iter().take(count).sum())
        .collect();
    let mut total: usize = used.iter().sum();
    let mut order = Vec::new();
    while total <= room {
        let Some(next) = (0..all.len())
            .filter(|&list| counts[list] < all[list])
            .min_by_key(|&list| used[list])
        else {
            break;
        };
        let size = sizes[next][counts[next]];
        used[next] += size;
        total += size;
        counts[next] += 1;
        order.push(next);
    }
    let (mut low, mut high) = (0, order.len());
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        let mut take = floor.clone();
        for &list in &order[..middle] {
            take[list] += 1;
        }
        let trial = frame.assemble(&base, &take);
        if serialized_len(&trial) <= room {
            low = middle;
            page = trial;
        } else {
            high = middle - 1;
        }
    }
    *result = page;
    Ok(())
}

fn envelope_wrapper_bytes(request: &BlueprintRequest) -> usize {
    serde_json::to_vec(&crate::api::BlueprintResponse::success(
        request.request_id.clone(),
        request.generation.clone(),
        Value::Null,
    ))
    .map(|bytes| bytes.len().saturating_sub(4))
    .unwrap_or(0)
}

/// Fit the result of any operation to the request's byte bound (#554). Operations that fit their
/// own result are untouched (already within the bound). A larger object result is cut the same way
/// a query is, and the cut is recorded: an `omissions` receipt array is created when the result
/// has none, so nothing is dropped silently.
pub(crate) fn fit_any_result(
    result: &mut Value,
    request: &BlueprintRequest,
    context: &RequestContext,
) {
    let budget = Limits::from(request, context).bytes;
    if !result.is_object() {
        return;
    }
    let size = serde_json::to_vec(&*result)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX);
    if size <= budget.saturating_sub(1024) {
        return;
    }
    if !result.get("omissions").is_some_and(Value::is_array) {
        result["omissions"] = Value::Array(Vec::new());
    }
    fit_envelope_bytes(result, budget, request);
}

/// Fit a response body to `budget` bytes (the whole wire envelope, as `Response::validate`
/// bounds it) the same way `fit_any_result` does, for a caller that works to a fixed ceiling
/// rather than the request's: the largest collections are halved and every cut is recorded as a
/// `byte_ceiling` omission, creating the `omissions` receipt when the body has none.
pub(crate) fn fit_to_byte_ceiling(result: &mut Value, budget: usize, request: &BlueprintRequest) {
    if !result.is_object() {
        return;
    }
    if !result.get("omissions").is_some_and(Value::is_array) {
        result["omissions"] = Value::Array(Vec::new());
    }
    fit_envelope_bytes(result, budget, request);
}

/// Graph and diagnostic sections a `projection: "candidates"` caller (Pull
/// federation) never consumes; Explorer and diagnostics request them.
const PRESENTATIONAL_SECTIONS: [&str; 6] = [
    "nodes",
    "edges",
    "depths",
    "impact",
    "recallCircuit",
    "orientation",
];

fn fit_envelope_bytes(result: &mut Value, budget: usize, request: &BlueprintRequest) {
    cut_collections(result, budget, request, 2);
}

/// Reduce every evidence entry outside the paged lists to the file and hash it cites, so the
/// answer-time check still re-hashes that file. Returns how many entries got shorter.
fn shorten_evidence(result: &mut Value, protected: &[&str]) -> usize {
    let Value::Object(top) = result else {
        return 0;
    };
    let mut stack: Vec<&mut Value> = top
        .iter_mut()
        .filter(|(key, _)| *key != "omissions" && !protected.contains(&key.as_str()))
        .map(|(_, value)| value)
        .collect();
    let mut shortened = 0;
    while let Some(node) = stack.pop() {
        match node {
            Value::Object(map) => {
                for (key, child) in map.iter_mut() {
                    match child {
                        Value::Array(entries) if key == "evidence" => {
                            for entry in entries.iter_mut().filter_map(Value::as_object_mut) {
                                let before = entry.len();
                                entry.retain(|name, _| name == "path" || name == "contentHash");
                                shortened += usize::from(entry.len() < before);
                            }
                        }
                        child => stack.push(child),
                    }
                }
            }
            Value::Array(list) => stack.extend(list.iter_mut()),
            _ => {}
        }
    }
    shortened
}

/// `fit_envelope_bytes` over the lists of at least `shortest` entries: 2 leaves every list one
/// entry, 1 also empties lists. Evidence is never emptied, only shortened.
fn cut_collections(result: &mut Value, budget: usize, request: &BlueprintRequest, shortest: usize) {
    if request.input.get("projection").and_then(Value::as_str) == Some("candidates") {
        if let Value::Object(object) = result {
            for section in PRESENTATIONAL_SECTIONS {
                object.remove(section);
            }
            object.insert("projection".into(), Value::String("candidates".into()));
        }
    }
    // `Response::validate` bounds the whole wire envelope, not just `result`.
    // Reserve the wrapper's serialized size so a fitted body cannot push the
    // response over the cap; `null` occupies 4 bytes in the success slot.
    let wrapper = envelope_wrapper_bytes(request);
    let budget = budget.saturating_sub(wrapper);
    fn envelope_size(value: &Value) -> usize {
        serde_json::to_vec(value)
            .map(|bytes| bytes.len())
            .unwrap_or(usize::MAX)
    }
    /// Locate the largest collection (array or object) in the envelope by
    /// serialized size. The candidate list is excluded while any other
    /// collection remains shrinkable so presentational projections drain
    /// before delivered evidence.
    /// Paths are tracked as key segments: object keys routinely contain `.`
    /// (file paths, node ids), so a dotted string cannot be navigated back.
    fn largest_collection(
        value: &Value,
        include_candidates: bool,
        protected: &[&str],
        shortest: usize,
    ) -> Option<(Vec<String>, usize)> {
        let mut best: Option<(Vec<String>, usize)> = None;
        let mut stack: Vec<(Vec<String>, &Value)> = vec![(Vec::new(), value)];
        while let Some((segments, node)) = stack.pop() {
            let path = segments.join(".");
            match node {
                Value::Array(list) => {
                    if path == "omissions" || path.ends_with(".omissions") {
                        continue;
                    }
                    let is_candidates = path == "candidateSet.candidates" || path == "candidates";
                    // Delivered evidence shrinks last and only by dropping
                    // whole candidates — inner evidence arrays are never
                    // gutted, so the candidate list is measured but not
                    // descended into.
                    // Emptying lists stays out of the paged items.
                    let paged = shortest < 2 && protected.contains(&path.as_str());
                    if !is_candidates && !paged {
                        for (index, child) in list.iter().enumerate() {
                            let mut child_path = segments.clone();
                            child_path.push(index.to_string());
                            stack.push((child_path, child));
                        }
                    }
                    if is_candidates && !include_candidates {
                        continue;
                    }
                    // A lone candidate larger than the whole budget is dropped
                    // (recorded as a byte_ceiling omission) rather than
                    // failing the entire response as oversized.
                    let evidence =
                        shortest < 2 && segments.last().is_some_and(|name| name == "evidence");
                    if !protected.contains(&path.as_str())
                        && !(evidence && list.len() == 1)
                        && (list.len() >= shortest || (is_candidates && list.len() == 1))
                    {
                        let size = serde_json::to_vec(node).map(|b| b.len()).unwrap_or(0);
                        if size > best.as_ref().map_or(0, |(_, current)| *current) {
                            best = Some((segments.clone(), size));
                        }
                    }
                }
                Value::Object(map) => {
                    // Only flat presentational maps are shrink candidates;
                    // semantic objects (candidateSet, receipts, orientation)
                    // must never lose arbitrary keys.
                    if path == "depths" && map.len() > 1 && !protected.contains(&"depths") {
                        let size = serde_json::to_vec(node).map(|b| b.len()).unwrap_or(0);
                        if size > best.as_ref().map_or(0, |(_, current)| *current) {
                            best = Some((segments.clone(), size));
                        }
                    }
                    for (key, child) in map {
                        let mut child_path = segments.clone();
                        child_path.push(key.clone());
                        stack.push((child_path, child));
                    }
                }
                _ => {}
            }
        }
        best
    }
    fn collection_at<'a>(value: &'a mut Value, segments: &[String]) -> Option<&'a mut Value> {
        let mut node = value;
        for segment in segments {
            node = match node {
                Value::Array(list) => list.get_mut(segment.parse::<usize>().ok()?)?,
                other => other.get_mut(segment.as_str())?,
            };
        }
        Some(node)
    }
    loop {
        if envelope_size(result) <= budget {
            return;
        }
        let protected = cursor_lists(request);
        let Some((segments, _)) = largest_collection(result, false, protected, shortest)
            .or_else(|| largest_collection(result, true, protected, shortest))
        else {
            let shortened = if shortest < 2 {
                shorten_evidence(result, protected)
            } else {
                0
            };
            if shortened == 0 {
                return;
            }
            if let Some(omissions) = result["omissions"].as_array_mut() {
                omissions.push(
                    json!({"reason": "byte_ceiling", "field": "evidence", "count": shortened}),
                );
            }
            continue;
        };
        let path = segments.join(".");
        if path == "freshnessReceipt.staleSources.paths" {
            // The answer's label counts the changed files after this cut.
            let stale = &mut result["freshnessReceipt"]["staleSources"];
            if stale.get("pathsCount").is_none() {
                stale["pathsCount"] = json!(stale["paths"].as_array().map_or(0, Vec::len));
            }
        }
        let Some(node) = collection_at(result, &segments) else {
            return;
        };
        let omitted = match node {
            Value::Array(list) => {
                let keep = list.len() / 2;
                let omitted = list.len() - keep;
                list.truncate(keep);
                omitted
            }
            Value::Object(map) => {
                let keep = map.len() / 2;
                let keys: Vec<String> = map.keys().skip(keep).cloned().collect();
                let omitted = keys.len();
                for key in keys {
                    map.remove(&key);
                }
                omitted
            }
            _ => return,
        };
        if omitted == 0 {
            return;
        }
        if let Some(omissions) = result["omissions"].as_array_mut() {
            // Repeated halving must not grow the receipt faster than the
            // payload shrinks. Preserve total cuts per field in one entry.
            if let Some(existing) = omissions
                .iter_mut()
                .find(|entry| entry["reason"] == "byte_ceiling" && entry["field"] == path)
            {
                existing["count"] = json!(existing["count"].as_u64().unwrap_or(0) + omitted as u64);
            } else {
                omissions.push(json!({"reason": "byte_ceiling", "field": path, "count": omitted}));
            }
        }
        if path == "candidateSet.candidates" {
            let kept = result["candidateSet"]["candidates"]
                .as_array()
                .map_or(0, Vec::len);
            result["candidateSet"]["candidateCount"] = json!(kept);
            result["candidateSet"]["truncated"] = json!(true);
            if result["candidateSet"]["state"] == "complete" {
                result["candidateSet"]["state"] = json!("partial");
            }
            if result["candidateSet"]["coverage"] == "complete" {
                result["candidateSet"]["coverage"] = json!("partial");
            }
        }
        if (path == "candidateSet.candidates" || path == "candidates")
            && result["state"] == "complete"
        {
            result["state"] = json!("partial");
        }
    }
}

/// Share of the remaining request deadline a search scan may spend before it returns the page it
/// has. The rest is left for the freshness receipt, the response fit and serialisation (#554).
const SEARCH_SCAN_SHARE: f64 = 0.6;
/// Nodes scanned between two clock reads. A search always scans at least one stride, so every
/// request makes progress even when its deadline is already spent.
const SEARCH_CLOCK_STRIDE: usize = 256;

/// Cursor for the next search page: a scan position in this generation's node order, bound to the
/// generation id and the normalized query so it cannot resume a different search (#554).
fn search_cursor(generation_id: &str, query: &str, position: usize) -> String {
    let payload = json!({
        "view": "search",
        "generationId": generation_id,
        "query": query,
        "position": position,
    });
    crate::architecture_views::base64url_encode(
        serde_json::to_string(&payload)
            .unwrap_or_default()
            .as_bytes(),
    )
}

/// Cursor for the next ranked search page: an offset into the query's ranked match list, bound to
/// the generation id and the normalized query.
fn rank_cursor(generation_id: &str, query: &str, offset: usize) -> String {
    let payload = json!({
        "view": "search",
        "generationId": generation_id,
        "query": query,
        "rank": offset,
    });
    crate::architecture_views::base64url_encode(
        serde_json::to_string(&payload)
            .unwrap_or_default()
            .as_bytes(),
    )
}

/// Where a search resumes: a scan position in node order (a deadline-limited scan) or an offset
/// into the ranked match list.
#[derive(Clone, Copy)]
enum SearchResume {
    Scan(usize),
    Rank(usize),
}

fn decode_search_cursor(
    cursor: Option<&str>,
    generation_id: &str,
    query: &str,
    total: usize,
) -> Result<SearchResume, BlueprintError> {
    let Some(cursor) = cursor else {
        return Ok(SearchResume::Scan(0));
    };
    let invalid = || {
        BlueprintError::new(
            "cursor_invalid",
            "Search cursor is malformed or does not match this query and generation.",
        )
    };
    let bytes = crate::architecture_views::base64url_decode(cursor).ok_or_else(invalid)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let ranked = value.get("rank").and_then(Value::as_u64);
    let position = match ranked {
        Some(rank) => rank,
        None => value
            .get("position")
            .and_then(Value::as_u64)
            .ok_or_else(invalid)?,
    } as usize;
    let valid = value.get("view").and_then(Value::as_str) == Some("search")
        && value.get("generationId").and_then(Value::as_str) == Some(generation_id)
        && value.get("query").and_then(Value::as_str) == Some(query)
        && position <= total;
    if !valid {
        return Err(invalid());
    }
    Ok(if ranked.is_some() {
        SearchResume::Rank(position)
    } else {
        SearchResume::Scan(position)
    })
}

/// Aider's personalized PageRank (`repomap.py`), applied to a search's matches (rightkit#2170
/// ranking row of the OSS gap table). Edges run referencer to definer; the walk restarts at the
/// matched nodes, so a node that many matches point at outranks a leaf that only matches by name.
const PPR_DAMPING: f64 = 0.85;
const PPR_ITERATIONS: usize = 50;
const PPR_TOLERANCE: f64 = 1e-6;
/// Weight of the self edge Aider gives a definition nothing references.
const PPR_SELF_EDGE: f64 = 0.1;
/// Aider multipliers: a mentioned identifier, a long snake, kebab or camel identifier, a private
/// `_` name, a name defined in more than `PPR_COMMON_DEFINITIONS` places, and a referencer that is
/// itself a seed (Aider's chat files).
const PPR_MENTIONED: f64 = 10.0;
const PPR_DISTINCTIVE: f64 = 10.0;
const PPR_PRIVATE: f64 = 0.1;
const PPR_COMMON: f64 = 0.1;
const PPR_SEED_REFERENCER: f64 = 50.0;
const PPR_COMMON_DEFINITIONS: usize = 5;
const PPR_DISTINCTIVE_LENGTH: usize = 8;
/// Share of the time left after the scan that ranking may spend.
const SEARCH_RANK_SHARE: f64 = 0.4;

fn distinctive_name(name: &str) -> bool {
    if name.chars().count() < PPR_DISTINCTIVE_LENGTH {
        return false;
    }
    let letters = name.chars().any(char::is_alphabetic);
    let snake = name.contains('_') && letters;
    let kebab = name.contains('-') && letters;
    let camel = !name.contains('_')
        && name.chars().any(char::is_uppercase)
        && name.chars().any(char::is_lowercase);
    snake || kebab || camel
}

/// Outcome of ranking a search's matches.
enum Ranked {
    Order(Vec<usize>),
    /// The generation holds no edge between two nodes, so a walk has nothing to rank by and the
    /// matches keep graph order.
    NoEdges,
    TimedOut,
}

/// Order of `matches` by exact-name tier, then personalized PageRank score (damping 0.85, restart
/// at every match, dangling mass returned to the matches), then node id. `TimedOut` when `until`
/// passes first, so a page is never ranked from a half-finished walk. The order is a pure function
/// of the generation and the query: edges are read in stored order and ties end on the id.
fn rank_matches(
    generation: &GraphGeneration,
    matches: &[(usize, &GraphNode)],
    terms: &[String],
    until: Instant,
) -> Ranked {
    let count = generation.nodes.len();
    let mut position: HashMap<&str, usize> = HashMap::with_capacity(count);
    let mut definitions: HashMap<&str, usize> = HashMap::new();
    for (index, node) in generation.nodes.iter().enumerate() {
        position.entry(node.id.as_str()).or_insert(index);
        if let Some(name) = node.name.as_deref() {
            *definitions.entry(name).or_insert(0) += 1;
        }
    }
    if Instant::now() >= until {
        return Ranked::TimedOut;
    }
    let mut seeds = vec![false; count];
    let mut seed_nodes = 0usize;
    for (_, node) in matches {
        if let Some(&index) = position.get(node.id.as_str()) {
            if !seeds[index] {
                seeds[index] = true;
                seed_nodes += 1;
            }
        }
    }
    let exact = |node: &GraphNode| {
        node.name
            .as_deref()
            .is_some_and(|name| terms.iter().any(|term| norm(name) == *term))
    };
    let multiplier = |index: usize| {
        let node = &generation.nodes[index];
        let Some(name) = node.name.as_deref() else {
            return 1.0;
        };
        let mut mul = 1.0;
        if exact(node) {
            mul *= PPR_MENTIONED;
        }
        if distinctive_name(name) {
            mul *= PPR_DISTINCTIVE;
        }
        if name.starts_with('_') {
            mul *= PPR_PRIVATE;
        }
        if definitions.get(name).copied().unwrap_or(0) > PPR_COMMON_DEFINITIONS {
            mul *= PPR_COMMON;
        }
        mul
    };

    let mut slot: HashMap<(usize, usize), usize> = HashMap::new();
    let mut pairs: Vec<(usize, usize, u32)> = Vec::new();
    let mut referenced = vec![false; count];
    for edge in &generation.edges {
        let Some(target) = edge.target.as_deref() else {
            continue;
        };
        let (Some(&from), Some(&to)) = (position.get(edge.source.as_str()), position.get(target))
        else {
            continue;
        };
        if from == to {
            continue;
        }
        referenced[to] = true;
        match slot.get(&(from, to)) {
            Some(&at) => pairs[at].2 += 1,
            None => {
                slot.insert((from, to), pairs.len());
                pairs.push((from, to, 1));
            }
        }
    }
    if pairs.is_empty() {
        return Ranked::NoEdges;
    }
    let mut weighted: Vec<(usize, usize, f64)> = Vec::with_capacity(pairs.len() + count / 4);
    for (from, to, refs) in pairs {
        let mut mul = multiplier(to);
        if seeds[from] {
            mul *= PPR_SEED_REFERENCER;
        }
        weighted.push((from, to, mul * f64::from(refs).sqrt()));
    }
    for (index, flag) in referenced.iter().enumerate() {
        if !flag {
            weighted.push((index, index, PPR_SELF_EDGE));
        }
    }
    if Instant::now() >= until {
        return Ranked::TimedOut;
    }

    let mut offsets = vec![0usize; count + 1];
    for (from, _, _) in &weighted {
        offsets[from + 1] += 1;
    }
    for index in 0..count {
        offsets[index + 1] += offsets[index];
    }
    let mut cursor = offsets.clone();
    let mut targets = vec![0usize; weighted.len()];
    let mut weights = vec![0f64; weighted.len()];
    let mut out_sum = vec![0f64; count];
    for (from, to, weight) in &weighted {
        let at = cursor[*from];
        cursor[*from] += 1;
        targets[at] = *to;
        weights[at] = *weight;
        out_sum[*from] += *weight;
    }

    let restart = 1.0 / seed_nodes.max(1) as f64;
    let personal: Vec<f64> = seeds
        .iter()
        .map(|&seed| if seed { restart } else { 0.0 })
        .collect();
    let mut rank = personal.clone();
    for _ in 0..PPR_ITERATIONS {
        if Instant::now() >= until {
            return Ranked::TimedOut;
        }
        let mut next = vec![0f64; count];
        let mut dangling = 0.0;
        for from in 0..count {
            if rank[from] == 0.0 {
                continue;
            }
            if out_sum[from] <= 0.0 {
                dangling += rank[from];
                continue;
            }
            let share = rank[from] / out_sum[from];
            for at in offsets[from]..offsets[from + 1] {
                next[targets[at]] += share * weights[at];
            }
        }
        let mut change = 0.0;
        for index in 0..count {
            let value = PPR_DAMPING * next[index]
                + (PPR_DAMPING * dangling + (1.0 - PPR_DAMPING)) * personal[index];
            change += (value - rank[index]).abs();
            next[index] = value;
        }
        rank = next;
        if change < PPR_TOLERANCE {
            break;
        }
    }

    let mut order: Vec<usize> = (0..matches.len()).collect();
    let score = |entry: usize| {
        position
            .get(matches[entry].1.id.as_str())
            .map_or(0.0, |&index| rank[index])
    };
    order.sort_by(|&a, &b| {
        exact(matches[b].1)
            .cmp(&exact(matches[a].1))
            .then_with(|| score(b).total_cmp(&score(a)))
            .then_with(|| matches[a].1.id.cmp(&matches[b].1.id))
    });
    Ranked::Order(order)
}

fn search(
    generation: &GraphGeneration,
    request: &BlueprintRequest,
    context: &RequestContext,
    limits: Limits,
) -> Result<Value, BlueprintError> {
    let query = request
        .input
        .get("query")
        .or_else(|| request.input.get("task"))
        .and_then(Value::as_str)
        .unwrap_or("");
    // #617: a query is split on whitespace and a node must contain every term (AND, each term
    // matched within one of the node's searchable fields). The per-term counts say which word hit,
    // so a multi-word miss is never silent. Only names, paths and provider evidence fields are
    // indexed: comments, doc comments and string literals are not, and a zero-hit answer says so.
    //
    // #554: the scan runs in the generation's node order and resumes from `cursor`. It stops when
    // the page is full, the end of the graph is reached, or its share of the deadline is spent,
    // and it always returns what it has with a `nextCursor` while more nodes remain. It never
    // answers `deadline_exceeded` or an empty page that hides the rest of the graph.
    let normalized = norm(query);
    let terms: Vec<String> = normalized.split_whitespace().map(str::to_owned).collect();
    let total = generation.nodes.len();
    let resume_at = decode_search_cursor(
        request.input.get("cursor").and_then(Value::as_str),
        &generation.generation_id,
        &normalized,
        total,
    )?;
    let (start, rank_offset) = match resume_at {
        SearchResume::Scan(position) => (position, 0),
        SearchResume::Rank(offset) => (0, offset),
    };
    let rank_eligible = start == 0;
    let scan_until = Instant::now() + context.deadline.remaining().mul_f64(SEARCH_SCAN_SHARE);
    let page_size = limits.candidates.max(1);
    let mut term_counts = vec![0usize; terms.len()];
    let mut matches: Vec<(usize, &GraphNode)> = Vec::new();
    let mut position = start;
    let mut deadline_stop = false;
    while position < total {
        let scanned = position - start;
        if scanned > 0 && scanned % SEARCH_CLOCK_STRIDE == 0 && Instant::now() >= scan_until {
            deadline_stop = true;
            break;
        }
        let node = &generation.nodes[position];
        let fields: Vec<String> = text(node).iter().map(|v| norm(v)).collect();
        let mut all = !terms.is_empty();
        for (index, term) in terms.iter().enumerate() {
            if fields.iter().any(|v| v.contains(term.as_str())) {
                term_counts[index] += 1;
            } else {
                all = false;
            }
        }
        position += 1;
        if all {
            matches.push((position - 1, node));
            if !rank_eligible && matches.len() >= page_size {
                break;
            }
        }
    }
    let mut scanned_to = position;
    let scanned_nodes = position - start;
    let scan_complete = position >= total && !deadline_stop;

    // A scan that read the whole graph ranks its matches by personalized PageRank and pages by
    // rank offset; a scan the deadline cut short keeps node order and pages by scan position, since
    // a ranking of part of the matches would not be the order a later page resumes.
    let mut omissions: Vec<Value> = Vec::new();
    let mut ranking = "scan_order";
    let mut rank_mode = false;
    let mut ranked_items: Option<Vec<(usize, &GraphNode)>> = None;
    let mut ranked_after = 0usize;
    let mut end = total;
    if rank_eligible && (rank_offset > 0 || matches.len() > 1) {
        let outcome = if scan_complete {
            let share = if rank_offset > 0 {
                1.0
            } else {
                SEARCH_RANK_SHARE
            };
            let until = Instant::now() + context.deadline.remaining().mul_f64(share);
            rank_matches(generation, &matches, &terms, until)
        } else {
            Ranked::TimedOut
        };
        match outcome {
            Ranked::Order(order) => {
                let from = rank_offset.min(order.len());
                let items: Vec<(usize, &GraphNode)> = order[from..]
                    .iter()
                    .take(page_size)
                    .enumerate()
                    .map(|(at, &entry)| (from + at, matches[entry].1))
                    .collect();
                ranked_after = from + items.len();
                end = order.len();
                ranking = "personalized_pagerank";
                rank_mode = true;
                ranked_items = Some(items);
            }
            outcome => {
                if rank_offset > 0 {
                    return Err(BlueprintError::new(
                        "cursor_invalid",
                        "Search cursor resumes a ranked order that could not be recomputed in time; restart the search without a cursor.",
                    ));
                }
                if matches!(outcome, Ranked::TimedOut) {
                    omissions.push(json!({
                        "reason": "ranking_unavailable",
                        "detail": "the scan or the ranking did not finish inside its share of the deadline, so matches are in graph order"
                    }));
                } else {
                    ranking = "scan_order_no_edges";
                }
            }
        }
    }
    let after;
    let matches: Vec<(usize, &GraphNode)> = match ranked_items {
        Some(items) => {
            after = ranked_after;
            items
        }
        None => {
            if matches.len() > page_size {
                matches.truncate(page_size);
                scanned_to = matches[page_size - 1].0 + 1;
            }
            after = scanned_to;
            matches
        }
    };

    // Fit the page to the byte bound one whole candidate at a time, so the page keeps as many
    // matches as fit and the cursor resumes at the first one left out. A single match larger than
    // the whole bound is skipped and named in an omission, so the scan still moves past it.
    let overhead = serde_json::to_vec(&envelope(
        request,
        &generation.generation_id,
        "complete",
        Map::from_iter([
            ("query".into(), json!(query)),
            ("candidates".into(), json!([])),
            ("omissions".into(), json!([])),
        ]),
    ))
    .map_or(0, |b| b.len());
    let budget = limits.bytes.saturating_sub(overhead);
    let mut used = 0usize;
    let mut kept: Vec<Value> = Vec::new();
    let mut kept_at: Vec<usize> = Vec::new();
    let mut resume = after;
    for (match_position, node) in &matches {
        let value = node_value(node);
        let size = serde_json::to_vec(&value).map_or(usize::MAX, |b| b.len() + 1);
        if size > budget {
            omissions.push(json!({
                "reason": "candidate_byte_ceiling",
                "id": node.id,
                "bytes": size,
            }));
            continue;
        }
        if used + size > budget {
            resume = *match_position;
            break;
        }
        used += size;
        kept.push(value);
        kept_at.push(*match_position);
    }
    let has_more = resume < end;
    if deadline_stop {
        omissions.push(json!({
            "reason": "deadline_partial",
            "scannedNodes": scanned_nodes,
            "nodeCount": total,
        }));
    }
    if kept.is_empty() && !has_more && omissions.is_empty() {
        omissions.push(json!({
            "reason": "no_symbol_match",
            "scope": "symbols_and_files",
            "searchedFields": ["name", "path", "qualifiedName", "symbol", "displayName", "text"],
            "textSearch": "evidence_text_only",
            "matchMode": "all_terms",
            "termCandidateCounts": term_counts_value(&terms, &term_counts),
            "detail": "no node name, path or provider evidence field contains every term; comments, doc comments and string literals are searched only where a provider stores them as evidence text"
        }));
    }
    let partial = has_more || !omissions.is_empty();
    let next_cursor = has_more.then(|| {
        if rank_mode {
            rank_cursor(&generation.generation_id, &normalized, resume)
        } else {
            search_cursor(&generation.generation_id, &normalized, resume)
        }
    });
    let candidate_count = kept.len();
    let mut result = envelope(
        request,
        &generation.generation_id,
        if partial { "partial" } else { "complete" },
        Map::from_iter([
            ("query".into(), json!(query)),
            ("requestedQuery".into(), json!(query)),
            ("matchMode".into(), json!("all_terms")),
            ("ranking".into(), json!(ranking)),
            (
                "termCandidateCounts".into(),
                term_counts_value(&terms, &term_counts),
            ),
            (
                "scanRange".into(),
                json!({"from": start, "to": scanned_to, "nodeCount": total}),
            ),
            ("candidates".into(), Value::Array(kept)),
            ("candidateCount".into(), json!(candidate_count)),
            (
                "nextCursor".into(),
                next_cursor.map_or(Value::Null, Value::String),
            ),
            ("omissions".into(), json!(omissions)),
        ]),
    );
    let ceiling = limits.bytes.saturating_sub(envelope_wrapper_bytes(request));
    if let Some(pattern) = request
        .input
        .get("astPattern")
        .filter(|pattern| pattern.is_object())
    {
        let mut structural = crate::ast_structural_search::search_ast_structure(
            generation,
            pattern,
            request
                .input
                .get("limit")
                .or_else(|| request.input.get("maxCandidates"))
                .and_then(Value::as_u64),
        );
        // The structural answer is not paged: it is cut to half the bound first, so it can never
        // leave no room for the matches the cursor pages through.
        let share = ceiling / 2;
        if serde_json::to_vec(&structural).map_or(true, |bytes| bytes.len() > share) {
            fit_to_byte_ceiling(&mut structural, share, request);
        }
        if let Some(object) = result.as_object_mut() {
            let extra = structural
                .get("omissions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if !extra.is_empty() {
                if let Some(list) = object.get_mut("omissions").and_then(Value::as_array_mut) {
                    list.extend(extra);
                }
                if object.get("state").and_then(Value::as_str) == Some("complete") {
                    object.insert("state".into(), json!("partial"));
                }
            }
            object.insert("structural".into(), structural);
        }
    }
    loop {
        let size = serde_json::to_vec(&result).map_or(0, |bytes| bytes.len());
        let Some(excess) = size.checked_sub(ceiling).filter(|excess| *excess > 0) else {
            break;
        };
        let Some(list) = result["candidates"].as_array_mut() else {
            break;
        };
        let mut freed = 0usize;
        let mut first_dropped = Value::Null;
        while freed < excess {
            let Some(dropped) = list.pop() else { break };
            freed += serde_json::to_vec(&dropped).map_or(0, |bytes| bytes.len() + 1);
            resume = kept_at.pop().unwrap_or(resume);
            first_dropped = dropped;
        }
        if freed == 0 {
            break;
        }
        let left = list.len();
        result["candidateCount"] = json!(left);
        if result["state"] == "complete" {
            result["state"] = json!("partial");
        }
        // A cursor back to the only candidate that did not fit would give the same empty page
        // again. It is named and passed instead; when the answer does not fit even without it, no
        // cursor is given, because every further page would be empty too.
        if left == 0 {
            let id = first_dropped["id"].clone();
            let bytes = serde_json::to_vec(&first_dropped).map_or(0, |bytes| bytes.len());
            if let Some(list) = result["omissions"].as_array_mut() {
                list.push(json!({
                    "reason": "candidate_byte_ceiling",
                    "id": id,
                    "bytes": bytes,
                }));
            }
            resume += 1;
        }
        result["nextCursor"] = if resume >= end {
            Value::Null
        } else if rank_mode {
            json!(rank_cursor(&generation.generation_id, &normalized, resume))
        } else {
            json!(search_cursor(
                &generation.generation_id,
                &normalized,
                resume
            ))
        };
        if left == 0 && serde_json::to_vec(&result).map_or(true, |bytes| bytes.len() > ceiling) {
            result["nextCursor"] = Value::Null;
            if let Some(list) = result["omissions"].as_array_mut() {
                list.push(json!({
                    "reason": "byte_bound_too_small",
                    "detail": "the byte bound cannot hold the response envelope and one candidate; ask again with a larger maxBytes",
                    "bytes": limits.bytes,
                }));
            }
        }
    }
    fit_envelope_bytes(&mut result, limits.bytes, request);
    Ok(result)
}

fn term_counts_value(terms: &[String], counts: &[usize]) -> Value {
    Value::Array(
        terms
            .iter()
            .zip(counts)
            .map(|(term, count)| json!({"term": term, "candidateCount": count}))
            .collect(),
    )
}

/// Append `incomplete_generation` to an envelope's top-level and candidate-set
/// omission lists, without disturbing anything else the operation produced.
fn note_incomplete_generation(result: &mut Value) {
    let Some(object) = result.as_object_mut() else {
        return;
    };
    let entry = omission("incomplete_generation", None);
    let already = |list: &Value| {
        list.as_array().is_some_and(|values| {
            values.iter().any(|value| {
                value.get("reason").and_then(Value::as_str) == Some("incomplete_generation")
            })
        })
    };
    match object.get_mut("omissions") {
        Some(list) if already(list) => {}
        Some(Value::Array(list)) => list.push(entry.clone()),
        _ => {
            object.insert("omissions".into(), json!([entry.clone()]));
        }
    }
    // An incomplete generation is never "complete" coverage. `candidate_set`
    // computed state/coverage before this omission existed, so downgrade them
    // here or the envelope would carry `incomplete_generation` alongside a
    // contradictory `state`/`coverage` of "complete".
    if object.get("state").and_then(Value::as_str) == Some("complete") {
        object.insert("state".into(), json!("partial"));
    }
    if let Some(set) = object
        .get_mut("candidateSet")
        .and_then(Value::as_object_mut)
    {
        match set.get_mut("omissions") {
            Some(list) if already(list) => {}
            Some(Value::Array(list)) => list.push(entry),
            _ => {
                set.insert("omissions".into(), json!([entry]));
            }
        }
        if set.get("state").and_then(Value::as_str) == Some("complete") {
            set.insert("state".into(), json!("partial"));
        }
        if set.get("coverage").and_then(Value::as_str) == Some("complete") {
            set.insert("coverage".into(), json!("partial"));
        }
        set.insert("truncated".into(), json!(true));
    }
}

pub fn execute_query(
    generation: &GraphGeneration,
    request: &BlueprintRequest,
    context: &RequestContext,
) -> Result<Value, BlueprintError> {
    execute_query_with_dense(generation, request, context, None)
}

/// Native owner supplies the deadline-bounded result; tests inject fake-derived
/// results here without touching the production model loader or global worker.
pub fn execute_query_with_dense(
    generation: &GraphGeneration,
    request: &BlueprintRequest,
    context: &RequestContext,
    dense: Option<DenseTaskResult>,
) -> Result<Value, BlueprintError> {
    let mut result = execute_query_impl(generation, request, context, dense)?;
    // An incomplete generation still holds valid indexed evidence: it served
    // it, rather than suppressing every candidate (which turned any oversized
    // or binary file, or a truncated walk, into zero context across the whole
    // system). The incompleteness is recorded as an omission, not fatal. A
    // suppressed response (an explicit exact-generation mismatch) is left as
    // produced -- that remains fail-closed.
    if !generation.complete && result.get("state").and_then(Value::as_str) != Some("suppressed") {
        note_incomplete_generation(&mut result);
    }
    Ok(result)
}

fn execute_query_impl(
    generation: &GraphGeneration,
    request: &BlueprintRequest,
    context: &RequestContext,
    dense: Option<DenseTaskResult>,
) -> Result<Value, BlueprintError> {
    // #554: a search answers with the page it can scan inside its deadline, so an expired deadline
    // here is not an error for it (see `search`).
    if request.method != Operation::Search {
        check(context)?;
    }
    let limits = Limits::from(request, context);
    // Only an explicit caller-requested generation that does not match the
    // sealed generation fails closed (an exact-freshness contract violation).
    // Worktree drift and generation incompleteness degrade instead (see the
    // wrapper above); they never reach this suppression.
    if stale(request, generation) {
        let omissions = vec![omission("stale_generation", None)];
        let set = candidate_set(
            "suppressed",
            std::iter::empty(),
            Some(0),
            true,
            omissions.clone(),
        );
        return Ok(envelope(
            request,
            &generation.generation_id,
            "suppressed",
            Map::from_iter([
                ("requestedSeed".into(), requested(&request.input, "seed")),
                (
                    "requestedTarget".into(),
                    requested(&request.input, "target"),
                ),
                ("requestedGeneration".into(), json!(request.generation)),
                ("omissions".into(), json!(omissions)),
                ("candidateSet".into(), set),
            ]),
        ));
    }
    match request.method {
        Operation::Search => search(generation, request, context, limits),
        Operation::Resolve => {
            // `symbol` is the existing direct-client spelling.  Retaining it
            // as an alias makes the native producer backward-compatible while
            // target remains the canonical Resolve field.
            let raw = request
                .input
                .get("target")
                .or_else(|| request.input.get("symbol"))
                .or_else(|| request.input.get("seed"))
                .or_else(|| request.input.get("nodeId"))
                .or_else(|| request.input.get("query"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let (_id, mut resolution) = resolve(generation, raw, limits, context)?;
            let mut state = resolution
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unresolved")
                .to_owned();
            // Legacy `service.mjs:resolve` reanchor fallback: when the direct
            // id/text lookup finds nothing and the caller supplied
            // `previousEvidence`, attempt a conservative re-anchor (exact
            // entity -> exact fingerprint -> unique normalized text) against
            // the current generation's nodes before giving up. A reanchored
            // hit is re-resolved by id so it goes through the same candidate
            // shaping as a direct hit.
            let mut reanchor_result: Option<Value> = None;
            // Re-anchoring is a fallback for a genuinely missing direct
            // lookup. An ambiguous direct tier is meaningful evidence and
            // must remain ambiguous rather than being silently collapsed by
            // a weaker historical anchor.
            if state == "unresolved" {
                if let Some(previous_evidence) = request.input.get("previousEvidence") {
                    let candidates: Vec<Value> = generation
                        .nodes
                        .iter()
                        .map(crate::reanchor::anchor_candidate)
                        .collect();
                    let reanchor =
                        crate::reanchor::reanchor_evidence(previous_evidence, &candidates);
                    if reanchor.get("state").and_then(Value::as_str) == Some("reanchored") {
                        if let Some(target_id) = reanchor.get("targetId").and_then(Value::as_str) {
                            let (_reanchored_id, reanchored_resolution) =
                                resolve(generation, target_id, limits, context)?;
                            if reanchored_resolution.get("state").and_then(Value::as_str)
                                == Some("resolved")
                            {
                                resolution = reanchored_resolution;
                                state = "resolved".to_owned();
                            }
                        }
                    }
                    reanchor_result = Some(reanchor);
                }
            }
            let resolved = resolution
                .get("candidates")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|value| serde_json::from_value::<GraphNode>(value.clone()).ok())
                .collect::<Vec<_>>();
            let total = resolution
                .get("candidateCount")
                .and_then(Value::as_u64)
                .map(|count| count as usize);
            let resolution_omissions = resolution
                .get("omissions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let set = candidate_set(
                &state,
                resolved.iter(),
                total,
                state != "resolved",
                resolution_omissions,
            );
            // Resolve's own `resolution.resolved`/`resolution.candidates` are raw graph-node
            // projections (id/kind/name/path/evidence) and never carried sourceRef/sourceHash,
            // while the sibling `candidateSet` derived just above always does (via
            // `source_bound_candidate`). Recall and Resolve must agree on those provenance
            // fields for the same node, so backfill them onto the outer envelope's resolution
            // view from the already-computed, source-bound `set` -- after the GraphNode reparse
            // above, so the strict `deny_unknown_fields` reparse of `candidates` is untouched.
            if let Some(by_id) = set
                .get("candidates")
                .and_then(Value::as_array)
                .map(|candidates| {
                    candidates
                        .iter()
                        .filter_map(|candidate| {
                            let id = candidate.get("id").and_then(Value::as_str)?;
                            let source_ref = candidate.get("sourceRef").cloned()?;
                            let source_hash = candidate.get("sourceHash").cloned()?;
                            Some((id.to_owned(), (source_ref, source_hash)))
                        })
                        .collect::<std::collections::BTreeMap<_, _>>()
                })
            {
                let backfill = |node: &mut Value| {
                    let Some(id) = node.get("id").and_then(Value::as_str).map(str::to_owned) else {
                        return;
                    };
                    let Some((source_ref, source_hash)) = by_id.get(&id) else {
                        return;
                    };
                    if let Some(object) = node.as_object_mut() {
                        object.insert("sourceRef".into(), source_ref.clone());
                        object.insert("sourceHash".into(), source_hash.clone());
                    }
                };
                if let Some(resolved_node) = resolution.get_mut("resolved") {
                    backfill(resolved_node);
                }
                if let Some(candidates) = resolution
                    .get_mut("candidates")
                    .and_then(Value::as_array_mut)
                {
                    for candidate in candidates.iter_mut() {
                        backfill(candidate);
                    }
                }
            }
            let mut fields = Map::from_iter([
                ("requestedTarget".into(), json!(raw)),
                ("resolution".into(), resolution),
                ("candidateSet".into(), set),
            ]);
            if let Some(reanchor) = reanchor_result {
                fields.insert("reanchor".into(), reanchor);
            }
            Ok(envelope(request, &generation.generation_id, &state, fields))
        }
        Operation::Recall => recall_op(generation, request, context, limits, dense),
        Operation::Neighborhood => {
            let mut result = crate::neighborhood::execute(generation, &request.input)?;
            if let Value::Object(object) = &mut result {
                object.insert("state".into(), json!("complete"));
            }
            Ok(result)
        }
        Operation::Traverse => {
            let freshness = crate::traverse_store::TraversalFreshness {
                source_state: request
                    .input
                    .get("sourceState")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned(),
                dirty_file_count: request
                    .input
                    .get("dirtyFileCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                generation_id: Some(generation.generation_id.clone()),
            };
            crate::traverse_store::execute(generation, &request.input, freshness)
        }
        Operation::Expand | Operation::Impact => {
            let raw = request
                .input
                .get("seed")
                .or_else(|| request.input.get("target"))
                .or_else(|| request.input.get("nodeId"))
                .or_else(|| request.input.get("task"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let (id, resolution) = resolve(generation, raw, limits, context)?;
            if id.is_empty() {
                let state = resolution
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("unresolved")
                    .to_owned();
                let mut omissions = resolution
                    .get("omissions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                omissions.push(omission("seed_unresolved", None));
                let set =
                    candidate_set(&state, std::iter::empty(), Some(0), true, omissions.clone());
                return Ok(envelope(
                    request,
                    &generation.generation_id,
                    &state,
                    Map::from_iter([
                        ("requestedSeed".into(), json!(raw)),
                        ("resolution".into(), resolution),
                        ("nodes".into(), json!([])),
                        ("edges".into(), json!([])),
                        ("omissions".into(), json!(omissions)),
                        ("candidateSet".into(), set),
                    ]),
                ));
            }
            let direction = if request.method == Operation::Impact {
                "in"
            } else {
                request
                    .input
                    .get("direction")
                    .and_then(Value::as_str)
                    .unwrap_or("both")
            };
            // The traversal budget is the transport ceiling, not the request's page budget, so
            // every page of a cursor walk sees the same lists that `page_envelope` slices.
            let traversal = Limits {
                bytes: MAX_RESPONSE_BYTES,
                ..limits
            };
            let (ids, edges, depths, mut omissions) =
                adjacent(generation, &id, direction, traversal, context)?;
            if request.method == Operation::Recall && limits.paths == 0 {
                omissions.push(omission("path_ceiling", None));
            }
            let nodes = node_map(generation);
            let values: Vec<_> = ids
                .iter()
                .filter_map(|i| nodes.get(i.as_str()).map(|n| node_value(n)))
                .take(limits.nodes)
                .collect();
            // BM04: classify every edge the bounded traversal actually reached
            // -- including targetless (unresolved dynamic) edges, which
            // `adjacent` now carries through instead of filtering -- via the
            // shared `ImpactFrontierClass` taxonomy. Exact structural
            // resolution never stands in for proof of behavioral impact or
            // test coverage; that distinction lives in the classifier itself.
            let impact_classes = if request.method == Operation::Impact {
                edges
                    .iter()
                    .map(|edge| {
                        let tier = edge
                            .evidence
                            .iter()
                            .find_map(|e| e.get("confidenceTier").and_then(Value::as_str));
                        let class = crate::model::ImpactFrontierClass::classify(
                            edge.target.as_deref(),
                            tier,
                        );
                        json!({"edgeId": edge.id, "class": class.as_str(), "nodeId": edge.source})
                    })
                    .collect::<Vec<_>>()
            } else {
                vec![]
            };
            if request.method == Operation::Impact && impact_classes.is_empty() {
                // No edge reached this frontier within bounds: absence of
                // evidence, not evidence of absence (ImpactFrontierClass::NotObserved).
                omissions.push(omission(
                    crate::model::ImpactFrontierClass::NotObserved.as_str(),
                    None,
                ));
            }
            let candidate_cap = limits.candidates.max(1);
            let reached_nodes = ids
                .iter()
                .filter_map(|id| nodes.get(id.as_str()).copied())
                .collect::<Vec<_>>();
            let candidates_truncated = reached_nodes.len() > candidate_cap;
            let candidate_nodes = reached_nodes
                .into_iter()
                .take(candidate_cap)
                .collect::<Vec<_>>();
            let candidate_omissions = omissions.clone();
            let set = candidate_set(
                "complete",
                candidate_nodes,
                Some(ids.len()),
                candidates_truncated || !candidate_omissions.is_empty(),
                candidate_omissions,
            );
            let state = set
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("partial")
                .to_owned();
            let mut fields = Map::from_iter([
                ("requestedSeed".into(), json!(raw)),
                ("resolution".into(), resolution),
                ("root".into(), json!(id)),
                (
                    "target".into(),
                    json!(if request.method == Operation::Impact {
                        nodes
                            .get(id.as_str())
                            .map(|n| node_value(n))
                            .unwrap_or(json!({"id":id}))
                    } else {
                        Value::Null
                    }),
                ),
                ("direction".into(), json!(direction)),
                ("nodes".into(), json!(values)),
                (
                    "edges".into(),
                    json!(edges.iter().map(|e| edge_value(e)).collect::<Vec<_>>()),
                ),
                ("depths".into(), json!(depths)),
                ("impact".into(), json!(impact_classes)),
                ("omissions".into(), json!(omissions)),
                ("candidateSet".into(), set),
            ]);
            if request.method == Operation::Impact {
                // Legacy `service.mjs:impact` parity: resolve the full seed
                // envelope (node/file/line/stack/diff/treeish families),
                // decompose change risk, and recommend tests -- additive
                // fields alongside the existing single-seed traversal above,
                // which stays the source of `nodes`/`edges`/`impact`.
                let seed_input = crate::change_impact::SeedEnvelopeInput {
                    file: request.input.get("file").and_then(Value::as_str),
                    files: request
                        .input
                        .get("files")
                        .and_then(Value::as_array)
                        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default(),
                    diff: request.input.get("diff").and_then(Value::as_str),
                    stack: request.input.get("stack").and_then(Value::as_str),
                    treeish_base: request
                        .input
                        .get("treeish")
                        .and_then(Value::as_str)
                        .or_else(|| request.input.get("base").and_then(Value::as_str)),
                    treeish_head: request.input.get("head").and_then(Value::as_str),
                    line: request.input.get("line").and_then(Value::as_u64),
                    node_id: request.input.get("nodeId").and_then(Value::as_str),
                    anchor: request.input.get("anchor").and_then(Value::as_str),
                    test: request.input.get("test").and_then(Value::as_str),
                    max_seeds: limits.seeds as u64,
                };
                let mut seed_envelope = crate::change_impact::resolve_impact_seed_envelope(
                    generation,
                    &generation.repo_root,
                    &generation.generation_id,
                    seed_input,
                );
                if seed_envelope
                    .get("seeds")
                    .and_then(Value::as_array)
                    .map(|s| s.is_empty())
                    .unwrap_or(true)
                    && !id.is_empty()
                {
                    // The generic `resolve()` above already found the primary
                    // seed via the fuzzy text index; fold it into the
                    // envelope rather than reporting an empty seed set.
                    if let Some(object) = seed_envelope.as_object_mut() {
                        object.insert("seeds".into(), json!([{"id": id, "reason": "resolved_seed", "exactness": "exact", "evidence": Value::Null}]));
                    }
                }
                let seed_ids: Vec<String> = seed_envelope
                    .get("seeds")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.get("id").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect();
                let changed_paths: Vec<String> = seed_envelope
                    .get("changedPaths")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                let impacted_ids: Vec<String> = values
                    .iter()
                    .filter_map(|n| n.get("id").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect();
                let edge_tiers: Vec<Option<String>> = edges
                    .iter()
                    .map(|edge| {
                        edge.evidence
                            .iter()
                            .find_map(|e| e.get("confidenceTier").and_then(Value::as_str))
                            .map(str::to_owned)
                    })
                    .collect();
                let risk = crate::analytics::decompose_change_risk(crate::analytics::RiskInput {
                    changed_paths,
                    impacted_ids: impacted_ids.clone(),
                    edge_confidence_tiers: edge_tiers,
                    truncated: fields
                        .get("omissions")
                        .and_then(Value::as_array)
                        .map(|o| !o.is_empty())
                        .unwrap_or(false),
                    ambiguous_seeds: 0,
                    stale: false,
                    cochange_score: request
                        .input
                        .get("cochangeScore")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                });
                let max_recs = request
                    .input
                    .get("maxTestRecommendations")
                    .and_then(Value::as_u64);
                let all_impacted: Vec<String> =
                    seed_ids.iter().cloned().chain(impacted_ids).collect();
                let test_recommendations = crate::test_recommendation::recommend_tests_for_impact(
                    generation,
                    &generation.generation_id,
                    &all_impacted,
                    max_recs,
                );
                if let Some(recs_omissions) = test_recommendations
                    .get("omissions")
                    .and_then(Value::as_array)
                {
                    if let Some(existing) =
                        fields.get_mut("omissions").and_then(Value::as_array_mut)
                    {
                        existing.extend(recs_omissions.iter().cloned());
                    }
                }
                if let Some(envelope_omissions) =
                    seed_envelope.get("omissions").and_then(Value::as_array)
                {
                    if let Some(existing) =
                        fields.get_mut("omissions").and_then(Value::as_array_mut)
                    {
                        existing.extend(envelope_omissions.iter().cloned());
                    }
                }
                fields.insert("seedEnvelope".into(), seed_envelope);
                fields.insert("risk".into(), risk);
                fields.insert("testRecommendations".into(), test_recommendations);
            }
            Ok(envelope(request, &generation.generation_id, &state, fields))
        }
        Operation::Path => {
            let from = requested(&request.input, "from")
                .as_str()
                .unwrap_or("")
                .to_owned();
            let to = requested(&request.input, "to")
                .as_str()
                .unwrap_or("")
                .to_owned();
            // Two empty ends are equal, which would answer as a found, empty path.
            if from.is_empty() || to.is_empty() {
                return Err(BlueprintError::invalid("path needs both `from` and `to`"));
            }
            let nodes = node_map(generation);
            // BPT-026 parity (lane GC14): bounded search now collects up to
            // `limits.paths` alternative from->to candidates instead of
            // stopping at the first BFS-found (shortest-hop) path, then
            // ranks them with the ported `recall_circuit::compare_paths`
            // non-compensatory ordering (semantic authority, then edge
            // confidence tier, before hop count) so the served path is at
            // least as good as the legacy JS producer, not merely shortest.
            let (raw_paths, mut path_omissions) =
                enumerate_paths(generation, &from, &to, limits, context)?;
            let ranked = rank_paths(generation, &from, raw_paths);
            let (path, path_edges, state) = match ranked {
                Some((node_ids, edge_refs, _atomic)) => (node_ids, edge_refs, "complete"),
                None => (Vec::new(), Vec::new(), "unresolved"),
            };
            let mut omissions = if state == "complete" {
                vec![]
            } else {
                vec![omission("path_not_found", None)]
            };
            omissions.append(&mut path_omissions);
            Ok(envelope(
                request,
                &generation.generation_id,
                state,
                Map::from_iter([
                    ("requestedFrom".into(), json!(from)),
                    ("requestedTo".into(), json!(to)),
                    ("found".into(), json!(state == "complete")),
                    (
                        "path".into(),
                        json!(path
                            .iter()
                            .filter_map(|i| nodes.get(i.as_str()).map(|n| node_value(n)))
                            .collect::<Vec<_>>()),
                    ),
                    (
                        "edges".into(),
                        json!(path_edges.into_iter().map(edge_value).collect::<Vec<_>>()),
                    ),
                    ("omissions".into(), json!(omissions)),
                ]),
            ))
        }
        Operation::Architecture => {
            // Lane WIRE1: legacy `service.mjs` view dispatch
            // (default/flows/liveness/processes/contracts/signatures/
            // orientation/projection/changes; see
            // blueprint/src/lib/application/service.mjs ~L730-791).
            // `view` absent or "summary" falls through unchanged to the
            // native BM03 task-orientation envelope below. Named views are
            // served by `crate::architecture_views::dispatch_view`, cached
            // through the dependency-dag `ProjectionCache` keyed on this
            // generation's repo root.
            if let Some(view) = request.input.get("view").and_then(Value::as_str) {
                if view != "summary" {
                    let mut result =
                        crate::architecture_views::dispatch_view(generation, request, view)?;
                    // Signature projection's V1 ordering is qualified-symbol
                    // order, with deterministic path/id tie breakers. The
                    // shared view owns cache/invalidation; this final native
                    // projection only restores ordering for closed graph
                    // evidence where qualifiedName is nested.
                    if view == "signatures" {
                        if let Some(rows) =
                            result.get_mut("signatures").and_then(Value::as_array_mut)
                        {
                            rows.sort_by(|left, right| {
                                let line = |row: &Value| {
                                    row.get("line").and_then(Value::as_u64).unwrap_or(u64::MAX)
                                };
                                let key = |row: &Value| {
                                    row.get("qualifiedName")
                                        .and_then(Value::as_str)
                                        .or_else(|| row.get("name").and_then(Value::as_str))
                                        .or_else(|| row.get("id").and_then(Value::as_str))
                                        .unwrap_or("")
                                        .to_ascii_lowercase()
                                };
                                line(left)
                                    .cmp(&line(right))
                                    .then_with(|| key(left).cmp(&key(right)))
                            });
                        }
                    }
                    return Ok(result);
                }
            }
            // BM03: every orientation section reports an explicit disposition
            // (evaluated/partial/unavailable/not_evaluated) via
            // `OrientationSectionV1` rather than a single hardcoded
            // "complete" envelope with empty arrays. An empty but *performed*
            // section (`empty_evaluated`) must stay distinguishable from a
            // section that was never run (`not_evaluated`) or that could not
            // be run for a resolved reason (`unavailable`).
            use crate::contracts::OrientationSectionV1;
            let orient = |section: OrientationSectionV1| {
                serde_json::to_value(&section).unwrap_or_else(
                    |_| json!({"disposition":"unavailable","reason":"serialize_failed"}),
                )
            };
            let task = request
                .input
                .get("task")
                .or_else(|| request.input.get("query"))
                .and_then(Value::as_str)
                .unwrap_or("");

            let (anchors_section, alternatives_section, resolved_id, resolution_meta) =
                if task.trim().is_empty() {
                    (
                        orient(OrientationSectionV1::not_evaluated("no_task_provided")),
                        orient(OrientationSectionV1::not_evaluated("no_task_provided")),
                        None,
                        Value::Null,
                    )
                } else {
                    let (id, resolution) = resolve(generation, task, limits, context)?;
                    let sentence = task.split_whitespace().nth(1).is_some();
                    let unresolved =
                        resolution.get("state").and_then(Value::as_str) == Some("unresolved");
                    let (id, resolution) = if id.is_empty() && unresolved && sentence {
                        match resolve_by_terms(generation, task, limits, context)? {
                            Some(found) => found,
                            None => (id, resolution),
                        }
                    } else {
                        (id, resolution)
                    };
                    // Preserve ambiguous alternatives, confidence/basis
                    // (resolutionTier), same-name decoys and low-confidence
                    // results exactly as `resolve` reports them.
                    let candidate_items: Vec<Value> = resolution
                        .get("candidates")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let ambiguous = resolution
                        .get("ambiguous")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let anchors = if candidate_items.is_empty() {
                        OrientationSectionV1::empty_evaluated()
                    } else {
                        // `resolve` does not truncate its candidate list (no
                        // separate ceiling is applied beyond what it returns), so
                        // the returned items ARE the total known set: state that
                        // count explicitly (BM03) rather than omitting it.
                        let total = candidate_items.len() as u64;
                        OrientationSectionV1::evaluated(candidate_items.clone(), Some(total), false)
                    };
                    let alternatives = if ambiguous {
                        let total = candidate_items.len() as u64;
                        OrientationSectionV1::evaluated(candidate_items, Some(total), false)
                    } else {
                        OrientationSectionV1::empty_evaluated()
                    };
                    (
                        orient(anchors),
                        orient(alternatives),
                        if id.is_empty() { None } else { Some(id) },
                        resolution,
                    )
                };

            let nodes = node_map(generation);
            let (callers_section, callees_section, impact_section, source_signature_section) =
                if let Some(id) = &resolved_id {
                    check(context)?;
                    let (caller_ids, _caller_edges, _caller_depths, _caller_omissions) =
                        adjacent(generation, id, "in", limits, context)?;
                    let callers_items: Vec<Value> = caller_ids
                        .iter()
                        .filter(|n| n.as_str() != id)
                        .filter_map(|n| nodes.get(n.as_str()).map(|node| node_value(node)))
                        .collect();
                    let (callee_ids, _callee_edges, _callee_depths, _callee_omissions) =
                        adjacent(generation, id, "out", limits, context)?;
                    let callees_items: Vec<Value> = callee_ids
                        .iter()
                        .filter(|n| n.as_str() != id)
                        .filter_map(|n| nodes.get(n.as_str()).map(|node| node_value(node)))
                        .collect();
                    let (_impact_ids, impact_edges, _impact_depths, _impact_omissions) =
                        adjacent(generation, id, "in", limits, context)?;
                    let impact_items: Vec<Value> = impact_edges.iter().map(|edge| {
                    let tier = edge.evidence.iter().find_map(|e| e.get("confidenceTier").and_then(Value::as_str));
                    let class = crate::model::ImpactFrontierClass::classify(edge.target.as_deref(), tier);
                    json!({"edgeId": edge.id, "class": class.as_str(), "nodeId": edge.source})
                }).collect();
                    let callers = if callers_items.is_empty() {
                        OrientationSectionV1::empty_evaluated()
                    } else {
                        let total = callers_items.len() as u64;
                        OrientationSectionV1::evaluated(callers_items, Some(total), false)
                    };
                    let callees = if callees_items.is_empty() {
                        OrientationSectionV1::empty_evaluated()
                    } else {
                        let total = callees_items.len() as u64;
                        OrientationSectionV1::evaluated(callees_items, Some(total), false)
                    };
                    let impact = if impact_items.is_empty() {
                        OrientationSectionV1::empty_evaluated()
                    } else {
                        let total = impact_items.len() as u64;
                        OrientationSectionV1::evaluated(impact_items, Some(total), false)
                    };
                    let source_signature = nodes
                        .get(id.as_str())
                        .map(|node| {
                            OrientationSectionV1::evaluated(vec![node_value(node)], Some(1), false)
                        })
                        .unwrap_or_else(|| {
                            OrientationSectionV1::unavailable("anchor_node_missing")
                        });
                    (
                        orient(callers),
                        orient(callees),
                        orient(impact),
                        orient(source_signature),
                    )
                } else {
                    let reason = "no_unique_anchor";
                    (
                        orient(OrientationSectionV1::unavailable(reason)),
                        orient(OrientationSectionV1::unavailable(reason)),
                        orient(OrientationSectionV1::unavailable(reason)),
                        orient(OrientationSectionV1::unavailable(reason)),
                    )
                };

            // Placeholders for the sections the engine fills from the repository
            // and the document projection (`orientation_sections`: owner,
            // component, config, governing claims, derived constraints). A
            // caller that runs this query without the engine receives them as
            // `not_evaluated` -- never as an empty-complete section.
            let not_implemented =
                |reason: &str| orient(OrientationSectionV1::not_evaluated(reason));

            // Test discovery: the existing test recommender, run on the resolved anchor. An evaluated
            // empty list means the anchor has no recommended tests; no anchor is unavailable.
            let tests_section = match &resolved_id {
                Some(id) => {
                    let recommendations = crate::test_recommendation::recommend_tests_for_impact(
                        generation,
                        &generation.generation_id,
                        std::slice::from_ref(id),
                        None,
                    );
                    let items: Vec<Value> = recommendations
                        .get("recommendations")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let total = items.len() as u64;
                    orient(OrientationSectionV1::evaluated(items, Some(total), false))
                }
                None => orient(OrientationSectionV1::unavailable("no_unique_anchor")),
            };

            Ok(envelope(
                request,
                &generation.generation_id,
                "complete",
                Map::from_iter([
                    ("task".into(), json!(task)),
                    ("resolution".into(), resolution_meta),
                    ("anchors".into(), anchors_section),
                    ("alternatives".into(), alternatives_section),
                    ("sourceSignature".into(), source_signature_section),
                    (
                        "owner".into(),
                        not_implemented("ownership_metadata_not_implemented"),
                    ),
                    (
                        "component".into(),
                        not_implemented("ownership_metadata_not_implemented"),
                    ),
                    ("callers".into(), callers_section),
                    ("callees".into(), callees_section),
                    ("tests".into(), tests_section),
                    ("impact".into(), impact_section),
                    (
                        "config".into(),
                        not_implemented("config_orientation_not_implemented"),
                    ),
                    (
                        "governingClaims".into(),
                        not_implemented("claims_orientation_not_implemented"),
                    ),
                    (
                        "derivedConstraints".into(),
                        not_implemented("claims_orientation_not_implemented"),
                    ),
                    (
                        "freshness".into(),
                        json!({"generationId":generation.generation_id,"complete":generation.complete}),
                    ),
                    ("omissions".into(), json!([])),
                ]),
            ))
        }
        _ => Err(BlueprintError::invalid(format!(
            "query does not support operation {}",
            request.method.as_str()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Bounds, CancellationToken, Deadline};

    const GENERATION: &str = "generation";
    const FIELDS: [&str; 3] = ["nodes", "edges", "impact"];

    fn request(max_bytes: usize, cursor: Option<&str>) -> BlueprintRequest {
        let mut request = BlueprintRequest::new("page", Operation::Impact, "repo");
        request.input["maxBytes"] = json!(max_bytes);
        if let Some(cursor) = cursor {
            request.input["cursor"] = json!(cursor);
        }
        request
    }

    fn context(request: &BlueprintRequest) -> RequestContext {
        RequestContext {
            scope: request.scope().expect("scope"),
            deadline: Deadline::from_millis(20_000, request.method).expect("deadline"),
            cancellation: CancellationToken::new(),
            bounds: Bounds::default(),
        }
    }

    /// Three lists much longer than a page, of items of uneven size.
    fn answer(count: usize) -> Value {
        let item = |kind: &str, index: usize| json!({"id": format!("{kind}-{index:05}"), "text": "x".repeat((index * 37) % 211)});
        let list = |kind: &str| (0..count).map(|i| item(kind, i)).collect::<Vec<_>>();
        let depths: Map<String, Value> = (0..count)
            .map(|i| (format!("nodes-{i:05}"), json!(1)))
            .collect();
        json!({
            "state": "complete", "requestedSeed": "seed", "root": "root", "omissions": [],
            "nodes": list("nodes"), "edges": list("edges"), "impact": list("impact"),
            "depths": depths,
        })
    }

    /// Follow the cursor to the end; `attached` bytes of receipts are added to every page after it
    /// is cut, as the engine adds its own, under a paging bound lowered by `reserve`.
    fn walk(full: &Value, max_bytes: usize, reserve: usize, attached: usize) -> Vec<Value> {
        let mut pages = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let outer = request(max_bytes, cursor.as_deref());
            let paging = request(max_bytes - reserve, cursor.as_deref());
            let mut page = full.clone();
            deliver_page(
                &mut page,
                &paging,
                &outer,
                &context(&outer),
                GENERATION,
                |page| {
                    page["receipt"] = json!("r".repeat(attached));
                    Ok(())
                },
            )
            .expect("page");
            let size = serialized_len(&page) + envelope_wrapper_bytes(&outer);
            assert!(size <= max_bytes, "page of {size} bytes over {max_bytes}");
            cursor = page["nextCursor"].as_str().map(str::to_owned);
            assert_eq!(page["truncated"] == json!(true), cursor.is_some());
            pages.push(page);
            assert!(pages.len() <= 3_000, "paging does not end");
            if cursor.is_none() {
                return pages;
            }
        }
    }

    fn assert_whole(full: &Value, pages: &[Value]) {
        for field in FIELDS {
            let collected: Vec<&Value> = pages
                .iter()
                .flat_map(|page| page[field].as_array().expect("list"))
                .collect();
            let expected: Vec<&Value> = full[field].as_array().expect("list").iter().collect();
            assert_eq!(collected, expected, "{field}: every item once, in order");
        }
        let depths: usize = pages
            .iter()
            .map(|page| page["depths"].as_object().map_or(0, Map::len))
            .sum();
        assert_eq!(depths, full["depths"].as_object().map_or(0, Map::len));
    }

    #[test]
    fn every_item_arrives_once_at_every_byte_bound() {
        let full = answer(400);
        for max_bytes in [2_048, 3_001, 8_192, 32_768] {
            let pages = walk(&full, max_bytes, 0, 0);
            assert!(pages.len() > 1);
            assert_whole(&full, &pages);
        }
    }

    #[test]
    fn receipts_larger_than_their_reserve_skip_nothing() {
        let full = answer(400);
        for (reserve, attached) in [(1_024, 3_000), (0, 600), (1_024, 6_000)] {
            assert_whole(&full, &walk(&full, 8_192, reserve, attached));
        }
    }

    #[test]
    fn pages_are_full_and_few() {
        let full = answer(400);
        let item_bytes: usize = FIELDS
            .iter()
            .flat_map(|field| full[*field].as_array().expect("list"))
            .map(|item| serialized_len(item) + 1)
            .sum::<usize>()
            + serialized_len(&full["depths"]);
        // The largest item with its depth entry, and the envelope, cursor and offsets.
        let (largest, frame) = (270, 950);
        for max_bytes in [2_048, 8_192, 32_768] {
            let pages = walk(&full, max_bytes, 0, 0);
            let bound = item_bytes.div_ceil(max_bytes - frame - largest) + 1;
            assert!(
                pages.len() <= bound,
                "{} pages of {max_bytes} bytes, bound {bound}",
                pages.len()
            );
            for page in &pages[..pages.len() - 1] {
                let size = serialized_len(page);
                assert!(
                    size + TIMING_RECEIPT_BYTES + largest + 200 > max_bytes,
                    "short page of {size} bytes under {max_bytes}"
                );
            }
        }
    }

    #[test]
    fn a_small_answer_is_returned_whole_without_a_cursor() {
        let full = answer(3);
        let pages = walk(&full, 16_384, 0, 0);
        assert_eq!(pages.len(), 1);
        assert!(pages[0].get("nextCursor").is_none());
        assert_whole(&full, &pages);
    }

    #[test]
    fn an_item_larger_than_a_page_is_refused_not_skipped() {
        let mut full = answer(20);
        full["nodes"][7]["text"] = json!("x".repeat(5_000));
        let mut cursor: Option<String> = None;
        let mut collected = 0;
        let error = loop {
            let request = request(2_048, cursor.as_deref());
            let mut page = full.clone();
            match page_envelope(&mut page, &request, &context(&request), GENERATION, 0) {
                Ok(()) => {
                    collected += page["nodes"].as_array().expect("list").len();
                    cursor = page["nextCursor"].as_str().map(str::to_owned);
                    assert!(cursor.is_some(), "the large item was passed over");
                }
                Err(error) => break error,
            }
        };
        assert_eq!(error.code, "blueprint_oversized");
        assert_eq!(collected, 7, "every item before the large one arrived");
    }

    fn node(id: &str) -> GraphNode {
        GraphNode {
            id: id.into(),
            kind: "symbol".into(),
            path: Some("src/a.rs".into()),
            name: Some(id.into()),
            generation_id: GENERATION.into(),
            evidence: vec![json!({"path": "src/a.rs", "contentHash": "h"})],
        }
    }

    fn call(source: &str, target: &str) -> GraphEdge {
        GraphEdge {
            id: format!("{source}->{target}"),
            kind: "CALLS".into(),
            source: source.into(),
            target: Some(target.into()),
            generation_id: GENERATION.into(),
            evidence: Vec::new(),
        }
    }

    fn graph(ids: &[&str], edges: &[(&str, &str)]) -> GraphGeneration {
        GraphGeneration {
            schema_version: crate::graph::GRAPH_SCHEMA_VERSION,
            provider: "native-rust".into(),
            provider_version: crate::graph::PROVIDER_VERSION.into(),
            generation_id: GENERATION.into(),
            source_hash: String::new(),
            repo_root: String::new(),
            complete: true,
            nodes: ids.iter().map(|id| node(id)).collect(),
            edges: edges.iter().map(|(a, b)| call(a, b)).collect(),
            files: Vec::new(),
            truncation_reasons: Vec::new(),
            scope_skips: Default::default(),
        }
    }

    fn ask(generation: &GraphGeneration, method: Operation, input: Value) -> Value {
        let mut request = BlueprintRequest::new("q", method, "repo");
        for (key, value) in input.as_object().expect("input") {
            request.input[key] = value.clone();
        }
        execute_query(generation, &request, &context(&request)).expect("answer")
    }

    #[test]
    fn a_second_slice_of_one_generation_is_searched_by_its_own_nodes() {
        let first = graph(&["alpha_ledger"], &[]);
        let second = graph(&["beta_invoice"], &[]);
        assert!(ranked_task_seeds(&first, "alpha ledger", 8).is_some());
        let hits = ranked_task_seeds(&second, "beta invoice", 8).expect("hits");
        assert_eq!(hits[0].id, "beta_invoice");
    }

    #[test]
    fn recall_emits_its_seed_first_however_its_id_sorts() {
        let generation = graph(&["zeta", "a1", "a2"], &[("zeta", "a1"), ("zeta", "a2")]);
        let answer = ask(
            &generation,
            Operation::Recall,
            json!({"seedIds": ["zeta"], "maxCandidates": 1, "maxBytes": 16_384}),
        );
        let candidates = answer["candidateSet"]["candidates"]
            .as_array()
            .expect("candidates");
        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].to_string().contains("zeta"), "{candidates:?}");
    }

    #[test]
    fn expand_in_both_directions_lists_each_edge_once() {
        let generation = graph(&["a", "b"], &[("a", "b")]);
        let answer = ask(&generation, Operation::Expand, json!({"seed": "a"}));
        assert_eq!(answer["edges"].as_array().expect("edges").len(), 1);
    }

    #[test]
    fn a_short_path_is_found_before_a_long_branch_spends_the_budget() {
        let generation = graph(
            &["a", "b", "c", "d", "e", "f"],
            &[("a", "b"), ("a", "c"), ("b", "d"), ("c", "e"), ("e", "f")],
        );
        let answer = ask(
            &generation,
            Operation::Path,
            json!({"from": "a", "to": "d", "maxEdges": 3}),
        );
        assert_eq!(answer["found"], json!(true));
        let ceilings = answer["omissions"]
            .as_array()
            .expect("omissions")
            .iter()
            .filter(|item| item["reason"] == "edge_ceiling")
            .count();
        assert_eq!(ceilings, 1);
    }

    #[test]
    fn a_short_path_is_found_when_the_budget_ends_before_its_middle_node() {
        let generation = graph(
            &["a", "b", "c", "d", "e"],
            &[("a", "b"), ("a", "c"), ("b", "e"), ("c", "d")],
        );
        let answer = ask(
            &generation,
            Operation::Path,
            json!({"from": "a", "to": "d", "maxEdges": 3}),
        );
        assert_eq!(answer["found"], json!(true));
        assert_eq!(answer["edges"].as_array().expect("edges").len(), 2);
    }

    #[test]
    fn a_path_without_both_ends_is_refused() {
        let generation = graph(&["a"], &[]);
        let request = BlueprintRequest::new("q", Operation::Path, "repo");
        let error = execute_query(&generation, &request, &context(&request)).expect_err("refused");
        assert_eq!(error.code, "invalid_request");
    }

    #[test]
    fn an_unchanged_symbol_is_re_anchored_by_its_portable_id() {
        let mut generation = graph(&["renamed"], &[]);
        generation.nodes[0].evidence = vec![json!({"portableId": "bp:symbol:1"})];
        let answer = ask(
            &generation,
            Operation::Resolve,
            json!({"target": "gone", "previousEvidence": {"portableId": "bp:symbol:1"}}),
        );
        assert_eq!(answer["state"], json!("resolved"), "{answer}");
    }
}
