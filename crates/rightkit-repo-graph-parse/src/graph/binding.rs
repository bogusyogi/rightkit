//! Symbol indexes, call binding and edge resolution.
use super::*;

pub(super) fn merge_facts(
    lex_nodes: Vec<GraphNode>,
    mut lex_edges: Vec<GraphEdge>,
    ast_nodes: Vec<GraphNode>,
    mut ast_edges: Vec<GraphEdge>,
    compiler: Option<CompilerFacts>,
) -> (Vec<GraphNode>, Vec<GraphEdge>) {
    reconcile_imports(&mut lex_edges, &mut ast_edges);
    let mut nodes: BTreeMap<String, (u8, GraphNode)> = BTreeMap::new();
    let mut edges: BTreeMap<String, (u8, GraphEdge)> = BTreeMap::new();
    let insert_node = |map: &mut BTreeMap<String, (u8, GraphNode)>, rank: u8, node: GraphNode| {
        if map.get(&node.id).is_none_or(|(old, _)| rank < *old) {
            map.insert(node.id.clone(), (rank, node));
        }
    };
    let insert_edge = |map: &mut BTreeMap<String, (u8, GraphEdge)>, rank: u8, edge: GraphEdge| {
        if map.get(&edge.id).is_none_or(|(old, _)| rank < *old) {
            map.insert(edge.id.clone(), (rank, edge));
        }
    };
    for n in lex_nodes {
        insert_node(&mut nodes, 2, n);
    }
    for e in lex_edges {
        insert_edge(&mut edges, 2, e);
    }
    for n in ast_nodes {
        insert_node(&mut nodes, 1, n);
    }
    for e in ast_edges {
        insert_edge(&mut edges, 1, e);
    }
    if let Some(facts) = compiler {
        for n in facts.nodes {
            insert_node(&mut nodes, 0, n);
        }
        for e in facts.edges {
            insert_edge(&mut edges, 0, e);
        }
    }
    (
        nodes.into_values().map(|(_, n)| n).collect(),
        edges.into_values().map(|(_, e)| e).collect(),
    )
}

/// Name → candidate-symbol index for CALLS resolution. Build once over a
/// node set and reuse across every edge batch resolved against it; the prior
/// form rebuilt this map per affected file, which dominated incremental
/// refreshes on large graphs.
pub fn symbol_index<'a, I>(nodes: I) -> HashMap<String, Vec<&'a GraphNode>>
where
    I: Iterator<Item = &'a GraphNode>,
{
    nodes
        .filter_map(|node| {
            if node.kind == "symbol" {
                node.name.clone().map(|name| (name, node))
            } else if node.kind == "file" {
                node.path
                    .clone()
                    .map(|path| (format!("{FILE_INDEX_PREFIX}{path}"), node))
            } else {
                None
            }
        })
        .fold(HashMap::new(), |mut m, (k, v)| {
            m.entry(k).or_default().push(v);
            m
        })
}

pub(super) fn carries_call_name(edge: &GraphEdge) -> bool {
    edge.evidence
        .first()
        .and_then(|evidence| evidence.get("callName"))
        .and_then(Value::as_str)
        .is_some()
}

/// A call left ambiguous by name alone is bound to the candidates its own file imports, as the
/// legacy resolver preferred an imported-file match to a repository-wide one. Each bound edge
/// keeps the call name and carries the cross-file heuristic tier.
/// The labels a symbol node's first evidence names (`Function`, `Method`, ...).
pub fn node_labels(node: &GraphNode) -> Vec<String> {
    node.evidence
        .first()
        .and_then(|evidence| evidence.get("labels"))
        .and_then(Value::as_array)
        .map(|labels| {
            labels
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn is_callable(node: &GraphNode) -> bool {
    node_labels(node)
        .iter()
        .any(|label| label == "Function" || label == "Method")
}

pub(super) fn bind_ambiguous_calls_to_imports(edges: &mut Vec<GraphEdge>, nodes: &[GraphNode]) {
    bind_ambiguous_calls(edges, nodes.iter());
}

pub(super) fn bind_ambiguous_calls<'a>(
    edges: &mut Vec<GraphEdge>,
    callables: impl Iterator<Item = &'a GraphNode>,
) {
    let mut imported: HashMap<&str, HashSet<&str>> = HashMap::new();
    for edge in edges.iter() {
        if edge.kind != "IMPORTS" {
            continue;
        }
        let Some(target) = edge.target.as_deref() else {
            continue;
        };
        if let (Some(from), Some(to)) = (
            edge.source.strip_prefix("file:"),
            target.strip_prefix("file:"),
        ) {
            imported.entry(from).or_default().insert(to);
        }
    }
    if imported.is_empty() {
        return;
    }
    let mut by_name: HashMap<&str, Vec<&GraphNode>> = HashMap::new();
    for node in callables.filter(|node| node.kind == "symbol" && is_callable(node)) {
        if let Some(name) = node.name.as_deref() {
            by_name.entry(name).or_default().push(node);
        }
    }
    let mut bound: Vec<GraphEdge> = Vec::new();
    let mut replaced: HashSet<usize> = HashSet::new();
    for (index, edge) in edges.iter().enumerate() {
        if !matches!(edge.kind.as_str(), "CALLS" | "TESTS") || edge.target.is_some() {
            continue;
        }
        let ambiguous = edge.evidence.iter().any(|evidence| {
            evidence.get("reason").and_then(Value::as_str) == Some("ambiguous call")
        });
        let Some(first) = edge.evidence.first() else {
            continue;
        };
        let (Some(name), Some(path)) = (
            first.get("callName").and_then(Value::as_str),
            first.get("path").and_then(Value::as_str),
        ) else {
            continue;
        };
        let (true, Some(imports), Some(candidates)) =
            (ambiguous, imported.get(path), by_name.get(name))
        else {
            continue;
        };
        let targets: Vec<&GraphNode> = candidates
            .iter()
            .copied()
            .filter(|node| {
                node.id != edge.source
                    && node
                        .path
                        .as_deref()
                        .is_some_and(|candidate| imports.contains(candidate))
            })
            .collect();
        if targets.is_empty() {
            continue;
        }
        replaced.insert(index);
        for target in targets {
            let mut rebound = edge.clone();
            rebound.id = format!("edge:{}:{}->{}", rebound.kind, rebound.source, target.id);
            rebound.target = Some(target.id.clone());
            rebound.evidence.retain(|evidence| {
                evidence.get("reason").and_then(Value::as_str) != Some("ambiguous call")
            });
            if let Some(object) = rebound.evidence.first_mut().and_then(Value::as_object_mut) {
                object.insert("resolved".into(), Value::Bool(true));
            }
            rebound.evidence.push(json!({"confidenceTier":"CROSS_FILE_HEURISTIC","confidence":ConfidenceTier::CrossFileHeuristic.score()}));
            bound.push(rebound);
        }
    }
    drop(imported);
    if replaced.is_empty() {
        return;
    }
    let mut position = 0usize;
    edges.retain(|_| {
        let keep = !replaced.contains(&position);
        position += 1;
        keep
    });
    edges.extend(bound);
}

/// The files each source file imports, from the resolved `IMPORTS` edges of `edges`.
pub(super) fn imported_files_by_source(edges: &[GraphEdge]) -> HashMap<String, Vec<String>> {
    let mut imported: HashMap<String, Vec<String>> = HashMap::new();
    for edge in edges.iter().filter(|edge| edge.kind == "IMPORTS") {
        if let (Some(from), Some(to)) = (
            edge.source.strip_prefix("file:"),
            edge.target.as_deref().and_then(|t| t.strip_prefix("file:")),
        ) {
            let paths = imported.entry(from.to_owned()).or_default();
            if !paths.iter().any(|path| path == to) {
                paths.push(to.to_owned());
            }
        }
    }
    imported
}

/// A definition as the resolver order sees it. Only the id, path and name are read, because a
/// full build and an incremental refresh both hold them (the refresh indexes identity stand-ins),
/// so both bind a call the same way. The container comes from the id, `symbol:<path>::<qualified>`.
/// Visibility is not in the index, so no candidate counts as exported and step 5 does not fire.
pub(super) fn resolver_candidate(node: &GraphNode) -> crate::resolver_order::Candidate {
    let path = node.path.clone().unwrap_or_default();
    let qualified = node
        .id
        .strip_prefix("symbol:")
        .and_then(|rest| rest.strip_prefix(path.as_str()))
        .and_then(|rest| rest.strip_prefix("::"))
        .unwrap_or_default();
    let container = qualified
        .rsplit_once("::")
        .or_else(|| qualified.rsplit_once('.'))
        .and_then(|(container, _)| container.rsplit([':', '.']).next())
        .filter(|container| !container.is_empty())
        .map(str::to_owned);
    crate::resolver_order::Candidate {
        id: node.id.clone(),
        path,
        name: node.name.clone().unwrap_or_default(),
        exported: false,
        container,
    }
}

/// Bind one call through the resolver order (work order 02.6) when its file is Rust, TypeScript
/// or Python. The scope facts the graph holds at this point are the file's own definitions (the
/// local scope) and the files it imports (the import step); other languages return `None` and keep
/// the name-count rule.
pub(super) fn resolve_by_order(
    edge: &GraphEdge,
    name: &str,
    candidates: &[&GraphNode],
    imports: &HashMap<String, Vec<String>>,
) -> Option<crate::resolver_order::Resolution> {
    let first = edge.evidence.first()?;
    let from_path = first.get("path").and_then(Value::as_str)?;
    let language = crate::resolver_order::Language::from_path(from_path)?;
    let definitions: Vec<crate::resolver_order::Candidate> = candidates
        .iter()
        .map(|node| resolver_candidate(node))
        .collect();
    let mut scope = crate::resolver_order::Scope::default();
    let mut same_file = definitions
        .iter()
        .filter(|candidate| candidate.path == from_path);
    if let (Some(only), None) = (same_file.next(), same_file.next()) {
        scope.locals.insert(name.to_owned(), only.id.clone());
    }
    if let Some(paths) = imports.get(from_path) {
        scope.imports.insert(name.to_owned(), paths.clone());
    }
    let reference = crate::resolver_order::Reference {
        from_path: from_path.to_owned(),
        name: name.to_owned(),
        qualifier: first
            .get("qualifier")
            .and_then(Value::as_str)
            .map(str::to_owned),
        enclosing_container: None,
    };
    Some(crate::resolver_order::resolve(
        language,
        &reference,
        &scope,
        &definitions,
    ))
}

/// The confidence tier a resolver rank names: 4 exact, 3 unique-but-unbound, 2 name match.
pub(super) fn tier_for_rank(rank: u8) -> ConfidenceTier {
    match rank {
        4 => ConfidenceTier::ExactResolution,
        3 => ConfidenceTier::SameFileLexical,
        _ => ConfidenceTier::CrossFileHeuristic,
    }
}

pub(super) fn resolve_edges_with_index(
    mut edges: Vec<GraphEdge>,
    functions: &HashMap<String, Vec<&GraphNode>>,
) -> Vec<GraphEdge> {
    let imports = imported_files_by_source(&edges);
    for edge in &mut edges {
        if !matches!(edge.kind.as_str(), "CALLS" | "TESTS") || edge.target.is_some() {
            continue;
        }
        let name = edge
            .evidence
            .first()
            .and_then(|e| e.get("callName"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let Some(name) = name else {
            continue;
        };
        if let Some(candidates) = functions.get(&name) {
            let ordered = resolve_by_order(edge, &name, candidates, &imports)
                .filter(|resolution| resolution.target.is_some());
            if let Some(resolution) = ordered {
                let tier = tier_for_rank(resolution.rank);
                edge.target = resolution.target;
                edge.evidence.iter_mut().for_each(|evidence| {
                    if let Some(object) = evidence.as_object_mut() {
                        object.insert("resolved".into(), Value::Bool(true));
                    }
                });
                edge.evidence.push(json!({"confidenceTier":tier.as_str(),"confidence":tier.score(),"resolverStep":resolution.step.map_or(0, |step| step as u8)}));
            } else if candidates.len() == 1 {
                edge.target = Some(candidates[0].id.clone());
                edge.evidence.iter_mut().for_each(|evidence| {
                    if let Some(object) = evidence.as_object_mut() {
                        object.insert("resolved".into(), Value::Bool(true));
                    }
                });
                edge.evidence.push(json!({"confidenceTier":"CROSS_FILE_HEURISTIC","confidence":ConfidenceTier::CrossFileHeuristic.score()}));
            } else if candidates.len() > 1 {
                edge.evidence.push(json!({"confidenceTier":"UNRESOLVED","confidence":0.0,"reason":"ambiguous call"}));
            }
        }
    }
    edges
}

pub(super) fn resolve_edges(
    edges: Vec<GraphEdge>,
    nodes: &[GraphNode],
    extra: &[GraphNode],
) -> Vec<GraphEdge> {
    resolve_edges_with_index(edges, &symbol_index(nodes.iter().chain(extra.iter())))
}

/// The kind, names and lines of one symbol.
pub(super) struct SymbolSpan<'a> {
    pub(super) kind: &'a str,
    pub(super) name: &'a str,
    pub(super) qualified: &'a str,
    pub(super) start: usize,
    pub(super) end: usize,
}

pub(super) fn symbol_node(
    file: &FileRecord,
    span: SymbolSpan<'_>,
    labels: &[String],
    provider: &str,
    tier: ConfidenceTier,
) -> GraphNode {
    let SymbolSpan {
        kind,
        name,
        qualified,
        start,
        end,
    } = span;
    GraphNode {
        id: format!("symbol:{}::{}", file.path, qualified),
        kind: kind.into(),
        path: Some(file.path.clone()),
        name: Some(name.into()),
        generation_id: String::new(),
        evidence: vec![
            json!({"path":file.path,"startLine":start,"endLine":end,"contentHash":file.content_hash,"labels":labels,"qualifiedName":qualified,"provider":provider,"precisionTier":if provider == "tree-sitter" { "AST" } else { "LEXICAL" },"confidenceTier":tier.as_str(),"confidence":tier.score()}),
        ],
    }
}

pub(super) fn contains_edge(
    source: &str,
    target: &str,
    file: &FileRecord,
    tier: ConfidenceTier,
) -> GraphEdge {
    edge_record("CONTAINS", source, Some(target), tier, file, true, None)
}

pub(super) fn edge_record(
    kind: &str,
    source: &str,
    target: Option<&str>,
    tier: ConfidenceTier,
    file: &FileRecord,
    resolved: bool,
    call_name: Option<&str>,
) -> GraphEdge {
    let target_label = target.unwrap_or_else(|| call_name.unwrap_or("unresolved"));
    let id = format!("edge:{kind}:{source}->{}", target_label);
    GraphEdge {
        id,
        kind: kind.into(),
        source: source.into(),
        target: target.map(str::to_owned),
        generation_id: String::new(),
        evidence: vec![
            json!({"path":file.path,"startLine":1,"endLine":1,"contentHash":file.content_hash,"provider":"native-rust","confidenceTier":tier.as_str(),"confidence":tier.score(),"resolved":resolved,"callName":call_name}),
        ],
    }
}

pub(super) fn import_edge(
    source: &str,
    target: Option<&str>,
    specifier: &str,
    file: &FileRecord,
    module_surface: &Value,
) -> GraphEdge {
    let mut edge = edge_record(
        "IMPORTS",
        source,
        target,
        if target.is_some() {
            ConfidenceTier::ExactResolution
        } else {
            ConfidenceTier::Unresolved
        },
        file,
        target.is_some(),
        Some(specifier),
    );
    if let Some(evidence) = edge.evidence.first_mut().and_then(Value::as_object_mut) {
        let compact = module_surface.get("language").and_then(Value::as_str) == Some("rust");
        let surface = if compact {
            json!({"path":module_surface["path"],"language":"rust","parseStatus":module_surface["parseStatus"]})
        } else {
            module_surface.clone()
        };
        evidence.insert("moduleSurface".into(), surface);
    }
    edge
}

/// A node as the store and the `Value`-shaped projections take it: the serialized node plus the
/// properties of `HOISTED_NODE_KEYS` found in its first evidence entry, at the top level. A file
/// node always carries `labels` (`File`) and `qualifiedName` (its path), as in the identity body.
/// A property already on the serialized node is never replaced; reading a node back drops every
/// key but the closed set of [`GraphNode`].
pub fn node_store_value(node: &GraphNode) -> Value {
    let mut value = serde_json::to_value(node).unwrap_or_else(|_| json!({"id": node.id}));
    let Some(object) = value.as_object_mut() else {
        return value;
    };
    if let Some(evidence) = node.evidence.first().and_then(Value::as_object) {
        for key in HOISTED_NODE_KEYS {
            if let Some(found) = evidence.get(*key) {
                object
                    .entry((*key).to_owned())
                    .or_insert_with(|| found.clone());
            }
        }
    }
    if node.kind == "file" {
        object
            .entry("labels".to_owned())
            .or_insert_with(|| json!(["File"]));
        if let Some(path) = &node.path {
            object
                .entry("qualifiedName".to_owned())
                .or_insert_with(|| json!(path));
        }
    }
    value
}
