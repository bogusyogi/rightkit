//! Native port of `blueprint/src/graph/traversal-cursor.mjs`.
//!
//! A continuation is a view of one repository generation and one exact query. It never
//! authorizes access; the engine still enforces root, generation and freshness.

use crate::api::BlueprintError;
use crate::architecture_views::{base64url_decode, base64url_encode};
use serde_json::{json, Map, Value};

pub const CURSOR_VERSION: u64 = 1;
pub const MAX_CURSOR_BYTES: usize = 8192;

fn invalid() -> BlueprintError {
    BlueprintError::new(
        "cursor_invalid",
        "Traversal cursor is malformed or does not match the served generation and query.",
    )
}

/// The binding a cursor is valid for: version, kind, generation, repository and the query
/// parameters. `freshness_generation`, when given, must equal `generation_id`.
pub fn traversal_binding(
    generation_id: &str,
    repository: Option<&str>,
    kind: &str,
    parameters: Value,
    freshness_generation: Option<&str>,
) -> Result<Map<String, Value>, BlueprintError> {
    if generation_id.is_empty() {
        return Err(BlueprintError::new(
            "graph_missing",
            "A sealed generation is required for traversal.",
        ));
    }
    if freshness_generation.is_some_and(|served| served != generation_id) {
        return Err(invalid());
    }
    let mut binding = Map::new();
    binding.insert("version".into(), json!(CURSOR_VERSION));
    binding.insert("kind".into(), json!(kind));
    binding.insert("generationId".into(), json!(generation_id));
    binding.insert("repository".into(), json!(repository));
    if let Value::Object(extra) = parameters {
        for (key, value) in extra {
            binding.insert(key, value);
        }
    }
    Ok(binding)
}

/// Decode `cursor` into the `(node, edge)` start offsets. No cursor starts at `(0, 0)`. A cursor
/// of another binding, with an offset past the row counts, or malformed is `cursor_invalid`.
pub fn decode_traversal_cursor(
    cursor: Option<&str>,
    binding: &Map<String, Value>,
    node_count: usize,
    edge_count: usize,
) -> Result<(usize, usize), BlueprintError> {
    let Some(cursor) = cursor else {
        return Ok((0, 0));
    };
    if cursor.is_empty()
        || cursor.len() > MAX_CURSOR_BYTES
        || !cursor
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err(invalid());
    }
    let bytes = base64url_decode(cursor).ok_or_else(invalid)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let Value::Object(object) = value else {
        return Err(invalid());
    };
    if object.len() != binding.len() + 2 {
        return Err(invalid());
    }
    for (key, expected) in binding {
        if object.get(key) != Some(expected) {
            return Err(invalid());
        }
    }
    let offset = |key: &str, limit: usize| -> Result<usize, BlueprintError> {
        let value = object
            .get(key)
            .and_then(Value::as_u64)
            .ok_or_else(invalid)? as usize;
        if value > limit {
            Err(invalid())
        } else {
            Ok(value)
        }
    };
    Ok((offset("node", node_count)?, offset("edge", edge_count)?))
}

/// Encode the continuation that resumes at `(node, edge)` under `binding`.
pub fn encode_traversal_cursor(binding: &Map<String, Value>, node: usize, edge: usize) -> String {
    let mut object = binding.clone();
    object.insert("node".into(), json!(node));
    object.insert("edge".into(), json!(edge));
    base64url_encode(Value::Object(object).to_string().as_bytes())
}
