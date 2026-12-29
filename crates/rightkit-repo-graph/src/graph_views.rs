//! The `graph` verbs of the legacy `blueprint.mjs` that read the generation envelope or the
//! tree: `graph manifest`, `graph audit-projection`, `graph schema` and `graph mermaid`.
//! `planner-status` is the host planner's answer and stays with the host.

use crate::api::BlueprintError;
use crate::engine;
use crate::graph_dir::{graph_db_display, graph_db_path};
use crate::store;
use crate::traverse_store::{graph_mermaid, TraverseOptions};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

fn graph_error(code: &str, message: impl Into<String>) -> BlueprintError {
    BlueprintError::new(code, message)
}

fn missing_store() -> BlueprintError {
    graph_error(
        "graph_missing",
        "Graph store is missing; run blueprint build",
    )
}

/// The generation envelope only (no nodes, no edges), cheap enough for a prompt-path hook: the
/// store schema version, generation id, provider, source observation, counts and completeness.
pub fn graph_manifest(root: &Path) -> Result<Value, BlueprintError> {
    let db_path = graph_db_path(root);
    if !db_path.exists() {
        return Err(missing_store());
    }
    let connection = store::open_store_read_only(&db_path).map_err(|error| {
        graph_error(
            "graph_corrupt",
            format!("Graph store is unreadable: {error}"),
        )
    })?;
    let envelope = store::read_generation_envelope(&connection)
        .map_err(|error| {
            graph_error(
                "graph_corrupt",
                format!("Graph store envelope is unreadable: {error}"),
            )
        })?
        .ok_or_else(|| {
            graph_error(
                "graph_missing",
                "Graph store holds no generation; run blueprint build",
            )
        })?;
    let version = store::current_schema_version(&connection).map_err(engine::store_error)?;
    let rows = store::stored_graph_rows(&connection).map_err(engine::store_error)?;
    let manifest = envelope.manifest.clone().unwrap_or(Value::Null);
    Ok(json!({
        "schemaVersion": 1,
        "storePath": graph_db_display(root),
        "storeSchemaVersion": version,
        "generationId": envelope.generation_id(),
        "provider": envelope.provider,
        "sourceObservation": envelope.source_observation,
        "repoRoot": envelope.repo_root,
        "counts": manifest.get("counts").cloned().unwrap_or_else(|| json!({"nodes": rows.0, "edges": rows.1})),
        "complete": manifest.get("complete").cloned().unwrap_or(Value::Null),
        "truncationReasons": manifest.get("truncationReasons").cloned().unwrap_or_else(|| json!([])),
        "manifestDigest": manifest.get("manifestDigest").cloned().unwrap_or(Value::Null),
    }))
}

/// What a `graph schema` request answers: the artifacts the graph exposes.
pub fn graph_schema() -> Value {
    json!({
        "schemaVersion": 1,
        "provider": "native-rust",
        "precisionTier": "AST",
        "artifacts": ["manifest", "nodes", "edges", "graph", "docTruth", "mermaid",
            "ContextCandidateSet", "neighborhood", "traverse", "overlay"],
    })
}

fn parsed_extensions() -> BTreeSet<String> {
    let languages = crate::lib_cli_languages::languages_json();
    languages
        .get("languages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|language| {
            language
                .get("extensions")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|ext| ext.trim_start_matches('.').to_ascii_lowercase())
        })
        .collect()
}

fn extension_of(path: &str) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
}

/// The compact discovery packet for an audit (`membrane.blueprint-packet.v1`): the indexed file
/// paths, language coverage and generation binding, with the current dirty and untracked paths
/// overlaid so a signed audit denominator covers the exact working tree. Without
/// `expected_generation` the graph must be fresh; with it, that exact complete generation is
/// projected without re-deriving tree freshness.
pub fn audit_projection(
    root: &Path,
    expected_generation: Option<&str>,
) -> Result<Value, BlueprintError> {
    let db_path = graph_db_path(root);
    if !db_path.exists() {
        return Err(missing_store());
    }
    let expected = expected_generation.filter(|value| !value.trim().is_empty());
    if expected.is_none() {
        let status = crate::cli::status(root.to_string_lossy().into_owned(), None)?;
        match status.get("state").and_then(Value::as_str) {
            Some("fresh") => {}
            Some("missing") => return Err(missing_store()),
            Some("corrupt") => {
                return Err(graph_error("graph_corrupt", "Graph store is unreadable"));
            }
            _ => {
                return Err(graph_error(
                    "graph_stale",
                    "Graph store is stale; run blueprint build",
                ));
            }
        }
    }
    let connection = store::open_store_read_only(&db_path).map_err(|error| {
        graph_error(
            "graph_corrupt",
            format!("Graph store is unreadable: {error}"),
        )
    })?;
    let envelope = store::read_generation_envelope(&connection).map_err(|error| {
        graph_error(
            "graph_corrupt",
            format!("Graph store envelope is unreadable: {error}"),
        )
    })?;
    let Some(generation_id) = envelope
        .as_ref()
        .and_then(|value| value.generation_id().map(str::to_owned))
    else {
        return Err(graph_error(
            "graph_missing",
            "Graph store holds no generation; run blueprint build",
        ));
    };
    let manifest = envelope
        .as_ref()
        .and_then(|value| value.manifest.clone())
        .unwrap_or(Value::Null);
    if let Some(expected) = expected {
        let complete = manifest.get("complete").and_then(Value::as_bool) == Some(true);
        if !complete || generation_id != expected {
            let mut error = graph_error(
                "graph_generation_changed",
                "Projected generation does not match the pinned generation from the caller's own build",
            );
            error.details = Some(Box::new(
                json!({"expectedGeneration": expected, "observedGeneration": generation_id}),
            ));
            return Err(error);
        }
    }
    // A generation built before a `.blueprintignore` edit may still hold an excluded file.
    let exclude = crate::analysis_scope::RepositoryExclude::load(root);
    let include = |path: &str| {
        let normalized = path.replace('\\', "/");
        !normalized.is_empty()
            && !normalized.starts_with(".agent/")
            && normalized != "docs/product.md"
            && normalized != "docs/architecture.md"
            && !exclude.withholds(&normalized)
            && root.join(&normalized).exists()
    };
    let mut files: BTreeSet<String> = BTreeSet::new();
    {
        let mut statement = connection
            .prepare("SELECT path FROM generation_leaf WHERE kind = 'file' ORDER BY path")
            .map_err(|error| graph_error("graph_corrupt", error.to_string()))?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| graph_error("graph_corrupt", error.to_string()))?;
        for row in rows.flatten() {
            if include(&row) {
                files.insert(row.replace('\\', "/"));
            }
        }
    }
    let overlay = crate::dirty_files::working_tree_summary(root);
    let available = overlay.get("available").and_then(Value::as_bool) == Some(true);
    let listed = |key: &str| -> Vec<String> {
        overlay
            .get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|path| path.replace('\\', "/"))
                    .collect()
            })
            .unwrap_or_default()
    };
    let dirty_tracked = listed("dirtyTracked");
    let untracked = listed("untracked");
    if available {
        for path in dirty_tracked.iter().chain(untracked.iter()) {
            if include(path) {
                files.insert(path.clone());
            } else {
                files.remove(path);
            }
        }
    }
    let parsed = parsed_extensions();
    let source_file_count = files
        .iter()
        .filter(|path| extension_of(path).is_some_and(|ext| parsed.contains(&ext)))
        .count();
    let unsupported: BTreeSet<String> = files
        .iter()
        .filter_map(|path| extension_of(path))
        .filter(|ext| !parsed.contains(ext))
        .collect();
    let observation = crate::git_source_observation::git_source_observation(&root.to_string_lossy())
        .map(|value| json!({"head": value.head, "dirty": value.dirty, "statusDigest": value.status_digest}));
    let count = |paths: &[String]| paths.iter().filter(|path| include(path)).count();
    Ok(json!({
        "schema": "membrane.blueprint-packet.v1",
        "status": "ready",
        "state": "ready",
        "generationId": generation_id,
        "pinnedGeneration": expected,
        "manifestDigest": manifest.get("manifestDigest").cloned().unwrap_or(Value::Null),
        "sourceObservation": observation,
        "files": files,
        "fileCount": files.len(),
        "sourceFileCount": source_file_count,
        "parsedExtensions": parsed,
        "unsupportedExtensions": unsupported,
        "overlay": if available {
            json!({"state": "ready", "dirtyTracked": count(&dirty_tracked), "untracked": count(&untracked)})
        } else {
            json!({"state": "unavailable", "dirtyTracked": 0, "untracked": 0})
        },
    }))
}

/// The Mermaid flowchart of a view (`architecture`, `neighbors`, `path`, `impact`) of the
/// current generation.
pub fn mermaid(
    root: &Path,
    view: &str,
    options: &TraverseOptions,
    limit: usize,
) -> Result<String, BlueprintError> {
    let db_path = graph_db_path(root);
    let (generation, _) = engine::load_current_shared(&db_path)?;
    Ok(graph_mermaid(&generation, view, options, limit))
}

/// `readIndexedMeta`: the generation envelope with row counts and the edge counts by kind, read
/// from the store without materialising the graph. `None` when the store holds no generation.
pub fn indexed_meta(root: &Path) -> Result<Option<Value>, BlueprintError> {
    let db_path = graph_db_path(root);
    if !db_path.exists() {
        return Err(missing_store());
    }
    let connection = store::open_store_read_only(&db_path).map_err(|error| {
        graph_error(
            "graph_corrupt",
            format!("Graph store is unreadable: {error}"),
        )
    })?;
    let Some(envelope) =
        store::read_generation_envelope(&connection).map_err(engine::store_error)?
    else {
        return Ok(None);
    };
    let rows = store::stored_graph_rows(&connection).map_err(engine::store_error)?;
    let kinds = store::edge_kind_counts(&connection).map_err(engine::store_error)?;
    Ok(Some(json!({
        "schemaVersion": envelope.schema_version.unwrap_or(1),
        "provider": envelope.provider,
        "manifest": envelope.manifest,
        "repoRoot": envelope.repo_root,
        "counts": {"nodes": rows.0, "edges": rows.1},
        "edgeKinds": kinds,
    })))
}

/// `indexedResolve`: one node by id through the store's keys, with `fresh` set when
/// `source_state` is `clean` or `fresh`. `None` when the id names no node.
pub fn indexed_resolve(
    root: &Path,
    node_id: &str,
    source_state: Option<&str>,
) -> Result<Option<Value>, BlueprintError> {
    let Some(meta) = indexed_meta(root)? else {
        return Ok(None);
    };
    let connection = store::open_store_read_only(&graph_db_path(root)).map_err(|error| {
        graph_error(
            "graph_corrupt",
            format!("Graph store is unreadable: {error}"),
        )
    })?;
    let Some(mut node) =
        store::load_node_by_id(&connection, node_id).map_err(engine::store_error)?
    else {
        return Ok(None);
    };
    if let Value::Object(fields) = &mut node {
        fields.insert(
            "fresh".into(),
            Value::Bool(matches!(source_state, Some("clean" | "fresh"))),
        );
    }
    let provider = meta
        .get("provider")
        .map(
            |provider| match provider.get("id").and_then(Value::as_str) {
                Some(id) => json!(id),
                None => provider.clone(),
            },
        )
        .filter(|provider| !provider.is_null())
        .unwrap_or_else(|| json!("unknown"));
    Ok(Some(
        json!({"schemaVersion": 1, "provider": provider, "node": node}),
    ))
}
