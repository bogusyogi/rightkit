//! Hierarchy, overrides and tests edges for one file (Blueprint work order 02.2).
//!
//! `structural_intelligence::augment_graph_generation` derives `INHERITS`, `IMPLEMENTS`,
//! `OVERRIDES` and `TESTS` edges over a whole generation, so before this module only a full build
//! produced them. A file owns the edges whose source it declares. This module runs the same pass
//! over a small generation that holds the file's own nodes and edges plus the stored definitions
//! its type names can bind to, and returns the edges the file owns, so a one-file refresh keeps
//! them and `impact` still recommends tests after it.

use std::collections::{BTreeSet, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use rightkit_db::rusqlite::{params, Connection};
use serde_json::Value;

use crate::api::BlueprintError;
use crate::delta_store::FactBatch;
use crate::graph::{FileRecord, GraphGeneration};
use crate::model::{GraphEdge, GraphNode};
use crate::structural_intelligence::{
    augment_graph_generation, STRUCTURAL_INTELLIGENCE_PROVIDER_ID,
    STRUCTURAL_INTELLIGENCE_PROVIDER_VERSION,
};

/// Relationship kinds a file owns through this pass.
pub const OWNED_KINDS: &[&str] = &["INHERITS", "IMPLEMENTS", "MIXES_IN", "OVERRIDES", "TESTS"];

/// Capitalised names looked up, and files whose members are loaded for override matching.
const MAX_NAMES: usize = 2_000;
const MAX_BASE_FILES: usize = 32;
const MAX_ROWS_PER_FILE: usize = 5_000;

static TYPE_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Z][A-Za-z0-9_]*\b").expect("type name pattern"));

fn failed(error: impl std::fmt::Display) -> BlueprintError {
    BlueprintError::new("blueprint_structural_read_failed", error.to_string())
}

fn stored_symbols(
    connection: &Connection,
    sql: &str,
    argument: &str,
    limit: usize,
) -> Result<Vec<GraphNode>, BlueprintError> {
    let mut statement = connection.prepare_cached(sql).map_err(failed)?;
    let mut rows = statement.query(params![argument]).map_err(failed)?;
    let mut nodes = Vec::new();
    while let Some(row) = rows.next().map_err(failed)? {
        if nodes.len() >= limit {
            break;
        }
        let id: String = row.get(0).map_err(failed)?;
        let kind: String = row.get(1).map_err(failed)?;
        let labels: String = row.get(2).map_err(failed)?;
        let name: String = row.get(3).map_err(failed)?;
        let qualified: String = row.get(4).map_err(failed)?;
        let path: String = row.get(5).map_err(failed)?;
        let evidence_text: String = row.get(6).map_err(failed)?;
        let mut evidence: Vec<Value> = serde_json::from_str(&evidence_text).unwrap_or_default();
        if evidence.is_empty() {
            evidence.push(Value::Object(serde_json::Map::new()));
        }
        if let Some(first) = evidence.first_mut().and_then(Value::as_object_mut) {
            let parsed: Value = serde_json::from_str(&labels).unwrap_or(Value::Null);
            first.entry("labels").or_insert(parsed);
            first
                .entry("qualifiedName")
                .or_insert(Value::String(qualified));
        }
        nodes.push(GraphNode {
            id,
            kind,
            path: Some(path),
            name: Some(name),
            generation_id: String::new(),
            evidence,
        });
    }
    Ok(nodes)
}

fn stored_imports(connection: &Connection, path: &str) -> Result<Vec<GraphEdge>, BlueprintError> {
    let mut statement = connection
        .prepare_cached("SELECT id, source, target FROM edges WHERE source = ?1 AND kind = 'IMPORTS' AND target IS NOT NULL")
        .map_err(failed)?;
    let mut rows = statement
        .query(params![format!("file:{path}")])
        .map_err(failed)?;
    let mut edges = Vec::new();
    while let Some(row) = rows.next().map_err(failed)? {
        edges.push(GraphEdge {
            id: row.get(0).map_err(failed)?,
            kind: "IMPORTS".to_owned(),
            source: row.get(1).map_err(failed)?,
            target: row.get::<_, Option<String>>(2).map_err(failed)?,
            generation_id: String::new(),
            evidence: Vec::new(),
        });
    }
    Ok(edges)
}

/// The edges `file` owns after a refresh: hierarchy, overrides and tests, from the file's resolved
/// facts (`own_nodes`, `own_edges`) and the stored definitions its type names can bind to, with the
/// file's own nodes as the pass enriched them (declaring type, parent symbol, raw declared type), so
/// a rebuilt row carries what a full build's carries (rightkit#2298). Reads the store; never writes.
pub fn structural_edges_for_file(
    connection: &Connection,
    file: &FileRecord,
    own_nodes: &[GraphNode],
    own_edges: &[GraphEdge],
) -> Result<(Vec<GraphEdge>, Vec<GraphNode>), BlueprintError> {
    let Some(text) = file.text.as_deref() else {
        return Ok((Vec::new(), Vec::new()));
    };
    let own_ids: HashSet<&str> = own_nodes.iter().map(|node| node.id.as_str()).collect();
    let names: BTreeSet<&str> = TYPE_NAME
        .find_iter(text)
        .map(|found| found.as_str())
        .collect();
    let mut nodes: Vec<GraphNode> = own_nodes.to_vec();
    let mut base_files: BTreeSet<String> = BTreeSet::new();
    for name in names.into_iter().take(MAX_NAMES) {
        // `lower(name)` is the one name index the store has, so the folded term lets the lookup
        // seek it; the exact-case term keeps the answer, and its rowid order, equal to the
        // unindexed `name = ?1` scan this replaces (one full symbol walk per capitalised word).
        for candidate in stored_symbols(
            connection,
            "SELECT id,kind,labels,name,qualified_name,path,evidence FROM symbols WHERE lower(name) = lower(?1) AND name = ?1 ORDER BY rowid",
            name,
            64,
        )? {
            let Some(path) = candidate.path.clone() else {
                continue;
            };
            if path != file.path && base_files.len() < MAX_BASE_FILES {
                base_files.insert(path);
            }
        }
    }
    // Members of the files that hold candidate bases, so an override can find its base method.
    let mut seen: HashSet<String> = nodes.iter().map(|node| node.id.clone()).collect();
    for path in &base_files {
        for node in stored_symbols(
            connection,
            "SELECT id,kind,labels,name,qualified_name,path,evidence FROM symbols WHERE path = ?1",
            path,
            MAX_ROWS_PER_FILE,
        )? {
            if seen.insert(node.id.clone()) {
                nodes.push(node);
            }
        }
    }
    let mut edges: Vec<GraphEdge> = own_edges
        .iter()
        .filter(|edge| edge.kind == "IMPORTS" || edge.kind == "CALLS" || edge.kind == "REFERENCES")
        .cloned()
        .collect();
    edges.extend(stored_imports(connection, &file.path)?);
    let before: HashSet<String> = edges.iter().map(|edge| edge.id.clone()).collect();
    let mut generation = GraphGeneration {
        schema_version: crate::graph::GRAPH_SCHEMA_VERSION,
        provider: "native-rust".into(),
        provider_version: crate::graph::PROVIDER_VERSION.into(),
        generation_id: String::new(),
        source_hash: String::new(),
        repo_root: String::new(),
        complete: true,
        nodes,
        edges,
        files: Vec::new(),
        truncation_reasons: Vec::new(),
        scope_skips: Default::default(),
    };
    augment_graph_generation(&mut generation, std::slice::from_ref(file));
    let enriched = generation
        .nodes
        .iter()
        .filter(|node| own_ids.contains(node.id.as_str()))
        .cloned()
        .collect();
    let edges = generation
        .edges
        .into_iter()
        .filter(|edge| !before.contains(&edge.id))
        .filter(|edge| OWNED_KINDS.contains(&edge.kind.as_str()))
        .filter(|edge| own_ids.contains(edge.source.as_str()))
        .collect();
    Ok((edges, enriched))
}

/// Wrap the file's structural edges as one fact batch under the structural provider, so the
/// delta owns and replaces them with the rest of the file's facts.
pub fn structural_batch(edges: Vec<GraphEdge>) -> FactBatch {
    FactBatch {
        provider_id: STRUCTURAL_INTELLIGENCE_PROVIDER_ID.to_owned(),
        provider_version: STRUCTURAL_INTELLIGENCE_PROVIDER_VERSION.to_owned(),
        nodes: Vec::new(),
        edges: edges
            .into_iter()
            .filter_map(|edge| serde_json::to_value(edge).ok())
            .collect(),
        dependencies: Vec::new(),
    }
}
