//! Framework intelligence on an incremental refresh (B5, rightkit#2170).
//!
//! A full build runs `framework_intelligence::augment_graph_generation` over the whole graph after
//! the per-file facts. A refresh replaces a changed file's facts, which drops the framework facts
//! that file owned. This runs the same pass for the changed files, against the stored graph with
//! the changed files' new facts in place, and returns the framework facts each changed file owns
//! as a provider batch, so the refresh stores what a full build would.

use crate::api::BlueprintError;
use crate::delta_store::FactBatch;
use crate::graph::{self, FileFacts, FileRecord, GraphGeneration};
use crate::model::{GraphEdge, GraphNode};
use rightkit_db::rusqlite::{self, Connection};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

fn db<T>(result: rusqlite::Result<T>) -> Result<T, BlueprintError> {
    result.map_err(|error| BlueprintError::new("blueprint_incremental_failed", error.to_string()))
}

fn stored_nodes(
    connection: &Connection,
    scope: &HashSet<&str>,
) -> Result<Vec<GraphNode>, BlueprintError> {
    let mut statement =
        db(connection.prepare("SELECT id, kind, name, qualified_name, path, labels FROM symbols"))?;
    let mut rows = db(statement.query([]))?;
    let mut nodes = Vec::new();
    while let Some(row) = db(rows.next())? {
        let path: String = db(row.get(4))?;
        let kind: String = db(row.get(1))?;
        if scope.contains(path.as_str()) || kind == "domain" {
            continue;
        }
        let labels: String = db(row.get(5))?;
        let labels: Value = serde_json::from_str(&labels).unwrap_or_else(|_| json!([]));
        let qualified: String = db(row.get(3))?;
        nodes.push(GraphNode {
            id: db(row.get(0))?,
            kind,
            name: Some(db(row.get(2))?),
            path: (!path.is_empty()).then_some(path),
            generation_id: String::new(),
            evidence: vec![json!({"labels": labels, "qualifiedName": qualified})],
        });
    }
    Ok(nodes)
}

fn stored_imports(
    connection: &Connection,
    scope: &HashSet<&str>,
) -> Result<Vec<GraphEdge>, BlueprintError> {
    let mut statement = db(connection.prepare(
        "SELECT id, source, target FROM edges WHERE kind = 'IMPORTS' AND target IS NOT NULL",
    ))?;
    let mut rows = db(statement.query([]))?;
    let mut edges = Vec::new();
    while let Some(row) = db(rows.next())? {
        let source: String = db(row.get(1))?;
        if source
            .strip_prefix("file:")
            .is_some_and(|path| scope.contains(path))
        {
            continue;
        }
        edges.push(GraphEdge {
            id: db(row.get(0))?,
            kind: "IMPORTS".into(),
            source,
            target: Some(db(row.get(2))?),
            generation_id: String::new(),
            evidence: Vec::new(),
        });
    }
    Ok(edges)
}

/// True for an edge framework intelligence made. A full build makes one only to a target that
/// exists, so a refresh drops it, rather than leaving it unresolved, when its target goes.
pub(crate) fn is_framework_edge(edge: &GraphEdge) -> bool {
    edge.evidence
        .first()
        .and_then(|evidence| evidence.get("provider"))
        .and_then(Value::as_str)
        == Some(crate::framework_intelligence::FRAMEWORK_INTELLIGENCE_PROVIDER_ID)
}

/// The files, outside `scope`, whose stored framework edges use one of `domains`. A domain node's
/// evidence lists every file that uses it, so recomputing it needs all of them.
fn other_users(
    connection: &Connection,
    domains: &HashSet<String>,
    scope: &HashSet<&str>,
) -> Result<Vec<String>, BlueprintError> {
    let mut statement = db(connection.prepare(
        "SELECT source, target, evidence FROM edges WHERE id LIKE '%:blueprint-framework-intelligence:%' AND (source LIKE 'domain:%' OR target LIKE 'domain:%')",
    ))?;
    let mut rows = db(statement.query([]))?;
    let mut users = std::collections::BTreeSet::new();
    while let Some(row) = db(rows.next())? {
        let source: String = db(row.get(0))?;
        let target: Option<String> = db(row.get(1))?;
        let touches = domains.contains(&source)
            || target
                .as_ref()
                .is_some_and(|target| domains.contains(target));
        if !touches {
            continue;
        }
        let evidence: String = db(row.get(2))?;
        let path = serde_json::from_str::<Value>(&evidence)
            .ok()
            .and_then(|value| {
                value
                    .get(0)
                    .and_then(|first| first.get("path"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        if let Some(path) = path.filter(|path| !scope.contains(path.as_str())) {
            users.insert(path);
        }
    }
    Ok(users.into_iter().collect())
}

fn stored_domains_of(
    connection: &Connection,
    scope: &HashSet<&str>,
) -> Result<HashSet<String>, BlueprintError> {
    let mut statement = db(connection.prepare(
        "SELECT source, target, evidence FROM edges WHERE id LIKE '%:blueprint-framework-intelligence:%' AND (source LIKE 'domain:%' OR target LIKE 'domain:%')",
    ))?;
    let mut rows = db(statement.query([]))?;
    let mut domains = HashSet::new();
    while let Some(row) = db(rows.next())? {
        let source: String = db(row.get(0))?;
        let target: Option<String> = db(row.get(1))?;
        let evidence: String = db(row.get(2))?;
        let path = serde_json::from_str::<Value>(&evidence)
            .ok()
            .and_then(|value| {
                value
                    .get(0)
                    .and_then(|first| first.get("path"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        if path.is_some_and(|path| scope.contains(path.as_str())) {
            for end in std::iter::once(source).chain(target) {
                if end.starts_with("domain:") {
                    domains.insert(end);
                }
            }
        }
    }
    Ok(domains)
}

fn evidence_path(edge: &GraphEdge) -> Option<&str> {
    edge.evidence
        .first()
        .and_then(|evidence| evidence.get("path"))
        .and_then(Value::as_str)
}

/// The framework facts each changed file owns after the refresh. `facts_by_path` holds the changed
/// files' new facts; the framework marks a full build puts on their own symbols (entry point,
/// `Screen`) are written into those facts here.
pub(crate) fn batches(
    connection: &Connection,
    facts_by_path: &mut HashMap<String, FileFacts>,
    scope: &[String],
    files: &[FileRecord],
    after_paths: &HashSet<String>,
    read: &dyn Fn(&str) -> Option<FileRecord>,
) -> Result<HashMap<String, FactBatch>, BlueprintError> {
    let in_scope: HashSet<&str> = scope.iter().map(String::as_str).collect();
    let mut nodes = stored_nodes(connection, &in_scope)?;
    for path in after_paths {
        if !in_scope.contains(path.as_str()) {
            nodes.push(GraphNode {
                id: format!("file:{path}"),
                kind: "file".into(),
                path: Some(path.clone()),
                name: None,
                generation_id: String::new(),
                evidence: Vec::new(),
            });
        }
    }
    let mut edges = stored_imports(connection, &in_scope)?;
    for path in scope {
        if let Some(facts) = facts_by_path.get(path) {
            nodes.push(facts.file.clone());
            nodes.extend(facts.nodes.iter().cloned());
            edges.extend(
                facts
                    .edges
                    .iter()
                    .filter(|edge| edge.kind == "IMPORTS")
                    .cloned(),
            );
        }
    }
    let before: HashMap<String, Value> = nodes
        .iter()
        .map(|node| (node.id.clone(), json!(node.evidence)))
        .collect();
    let run = |files: &[FileRecord]| {
        let mut generation = GraphGeneration {
            schema_version: 0,
            provider: String::new(),
            provider_version: String::new(),
            generation_id: String::new(),
            source_hash: String::new(),
            repo_root: String::new(),
            complete: true,
            nodes: nodes.clone(),
            edges: edges.clone(),
            files: Vec::new(),
            truncation_reasons: Vec::new(),
            scope_skips: Default::default(),
        };
        crate::framework_intelligence::augment_graph_generation(&mut generation, files);
        crate::portable_identity::attach_portable_identities(&mut generation, None);
        generation
    };
    let mut first = files.to_vec();
    first.sort_by(|left, right| left.path.cmp(&right.path));
    let mut generation = run(&first);
    let mut domains = stored_domains_of(connection, &in_scope)?;
    domains.extend(
        generation
            .nodes
            .iter()
            .filter(|node| node.kind == "domain")
            .map(|node| node.id.clone()),
    );
    let users = other_users(connection, &domains, &in_scope)?;
    if !users.is_empty() {
        let mut all = files.to_vec();
        all.extend(users.iter().filter_map(|path| read(path)));
        all.sort_by(|left, right| left.path.cmp(&right.path));
        generation = run(&all);
    }

    let provider = crate::framework_intelligence::FRAMEWORK_INTELLIGENCE_PROVIDER_ID;
    let mut owned_edges: HashMap<String, Vec<GraphEdge>> = HashMap::new();
    for edge in generation.edges {
        let from_framework = edge
            .evidence
            .first()
            .and_then(|evidence| evidence.get("provider"))
            .and_then(Value::as_str)
            == Some(provider);
        if !from_framework {
            continue;
        }
        if let Some(path) = evidence_path(&edge).filter(|path| in_scope.contains(path)) {
            owned_edges.entry(path.to_owned()).or_default().push(edge);
        }
    }
    let mut owned_nodes: HashMap<String, Vec<GraphNode>> = HashMap::new();
    for node in generation.nodes {
        if node.kind == "domain" {
            let owner = owned_edges.iter().find_map(|(path, edges)| {
                edges
                    .iter()
                    .any(|edge| {
                        edge.source == node.id || edge.target.as_deref() == Some(node.id.as_str())
                    })
                    .then(|| path.clone())
            });
            if let Some(owner) = owner {
                owned_nodes.entry(owner).or_default().push(node);
            }
            continue;
        }
        match before.get(&node.id) {
            None => {
                let owner = node
                    .path
                    .clone()
                    .filter(|path| in_scope.contains(path.as_str()))
                    .or_else(|| {
                        owned_edges.iter().find_map(|(path, edges)| {
                            edges
                                .iter()
                                .any(|edge| edge.target.as_deref() == Some(node.id.as_str()))
                                .then(|| path.clone())
                        })
                    });
                if let Some(owner) = owner {
                    owned_nodes.entry(owner).or_default().push(node);
                }
            }
            Some(evidence) if *evidence != json!(node.evidence) => {
                if let Some(path) = node.path.as_deref().filter(|path| in_scope.contains(path)) {
                    if let Some(facts) = facts_by_path.get_mut(path) {
                        if let Some(own) = facts.nodes.iter_mut().find(|own| own.id == node.id) {
                            own.evidence = node.evidence;
                        }
                    }
                }
            }
            Some(_) => {}
        }
    }
    let mut out = HashMap::new();
    for path in scope {
        let nodes = owned_nodes.remove(path).unwrap_or_default();
        let edges = owned_edges.remove(path).unwrap_or_default();
        if nodes.is_empty() && edges.is_empty() {
            continue;
        }
        out.insert(
            path.clone(),
            FactBatch {
                provider_id: provider.to_owned(),
                provider_version: graph::PROVIDER_VERSION.to_owned(),
                nodes: nodes.iter().map(graph::node_store_value).collect(),
                edges: edges
                    .into_iter()
                    .filter_map(|edge| serde_json::to_value(edge).ok())
                    .collect(),
                dependencies: Vec::new(),
            },
        );
    }
    Ok(out)
}
