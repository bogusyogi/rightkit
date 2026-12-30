//! Authenticated recovery surface and durable sink for exact pre-compaction transcripts.

use crate::api::DaemonState;
use crate::api_permissions::enforce_trusted_source_authority;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::get,
    Router,
};
pub(crate) use rightkit_agent_server_services::archives::SqliteCompactionArchiveSink;
use serde_json::{json, Value};

pub(crate) fn compaction_archive_routes() -> Router<DaemonState> {
    Router::new()
        .route(
            "/sessions/{id}/compaction-archives",
            get(list_compaction_archives),
        )
        .route(
            "/sessions/{id}/compaction-archives/{archive_id}",
            get(get_compaction_archive),
        )
}

/// The sessions whose archives a session can read: itself, then its single
/// predecessor chain through `forkedFromSessionId` (sessions rule 24). A fork
/// keeps one predecessor link to the source's archives and never merges two
/// parents; a cycle in stored data ends the walk.
fn archive_lineage(
    store: &rightkit_agent_engine_storage::Storage,
    session_id: &str,
) -> Vec<String> {
    let mut chain = vec![session_id.to_string()];
    while let Some(row) = store
        .get_session(chain.last().expect("non-empty"))
        .ok()
        .flatten()
    {
        let predecessor = serde_json::from_str::<Value>(&row.config_json)
            .ok()
            .and_then(|config| {
                config
                    .get("forkedFromSessionId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
        match predecessor {
            Some(id) if !id.is_empty() && !chain.contains(&id) => chain.push(id),
            _ => break,
        }
    }
    chain
}

async fn list_compaction_archives(
    State(state): State<DaemonState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let storage = state.storage.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    let store = storage.lock().await;
    let lineage = archive_lineage(&store, &id);
    let mut rows = Vec::new();
    for session_id in &lineage {
        rows.extend(
            store
                .list_compaction_archives(session_id)
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        );
    }
    Ok(Json(json!({
        "sessionId": id,
        "predecessorSessionId": lineage.get(1),
        "archives": rows.into_iter().map(metadata_json).collect::<Vec<_>>(),
    })))
}

async fn get_compaction_archive(
    State(state): State<DaemonState>,
    Path((id, archive_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let storage = state.storage.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    let store = storage.lock().await;
    let mut found = None;
    for session_id in archive_lineage(&store, &id) {
        match store.get_compaction_archive(&session_id, &archive_id) {
            Ok(row) => {
                found = Some(row);
                break;
            }
            Err(rightkit_agent_engine_storage::StorageError::NotFound(_)) => continue,
            Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
        }
    }
    let row = found.ok_or(StatusCode::NOT_FOUND)?;
    let messages: Vec<rightkit_agent_engine_protocol::TranscriptMessage> =
        serde_json::from_slice(row.transcript_json.as_deref().unwrap_or_default())
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({
        "id": row.id,
        "sessionId": row.session_id,
        "createdAt": row.created_at,
        "sha256": row.sha256,
        "byteLength": row.byte_length,
        "messageCount": row.message_count,
        "messages": messages,
    })))
}

pub(crate) fn metadata_json(row: rightkit_agent_engine_storage::CompactionArchiveRow) -> Value {
    json!({
        "id": row.id,
        "sessionId": row.session_id,
        "createdAt": row.created_at,
        "sha256": row.sha256,
        "byteLength": row.byte_length,
        "messageCount": row.message_count,
    })
}

pub(crate) fn compaction_archive_openapi_components() -> serde_json::Map<String, Value> {
    let mut schemas = serde_json::Map::new();
    schemas.insert(
        "CompactionArchiveMetadata".into(),
        json!({
            "type": "object",
            "required": ["id", "sessionId", "createdAt", "sha256", "byteLength", "messageCount"],
            "properties": {
                "id": {"type": "string"},
                "sessionId": {"type": "string"},
                "createdAt": {"type": "string"},
                "sha256": {"type": "string", "pattern": "^[0-9a-f]{64}$"},
                "byteLength": {"type": "integer", "minimum": 1},
                "messageCount": {"type": "integer", "minimum": 1}
            }
        }),
    );
    schemas.insert(
        "CompactionArchiveReceipt".into(),
        json!({
            "type": "object",
            "required": ["id", "sha256", "byteLength", "messageCount"],
            "properties": {
                "id": {"type": "string"},
                "sha256": {"type": "string", "pattern": "^[0-9a-f]{64}$"},
                "byteLength": {"type": "integer", "minimum": 1},
                "messageCount": {"type": "integer", "minimum": 1}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "CompactionModelPolicy".into(),
        json!({
            "type": "object",
            "required": ["modelId", "capacityKnown", "contextWindowTokens", "triggerPercent", "reserveTokens", "summaryMaxOutputTokens"],
            "properties": {
                "modelId": {"type": "string"},
                "capacityKnown": {"type": "boolean"},
                "contextWindowTokens": {"type": ["integer", "null"], "minimum": 1},
                "triggerPercent": {"type": ["integer", "null"], "minimum": 1, "maximum": 95},
                "reserveTokens": {"type": ["integer", "null"], "minimum": 1},
                "summaryMaxOutputTokens": {"type": ["integer", "null"], "minimum": 1}
            },
            "additionalProperties": false
        }),
    );
    schemas
}

pub(crate) fn compaction_archive_list_response_schema() -> Value {
    json!({
        "type": "object",
        "required": ["sessionId", "archives"],
        "properties": {
            "sessionId": {"type": "string"},
            "predecessorSessionId": {"type": ["string", "null"]},
            "archives": {
                "type": "array",
                "items": {"$ref": "#/components/schemas/CompactionArchiveMetadata"}
            }
        }
    })
}

pub(crate) fn compaction_archive_response_schema() -> Value {
    json!({
        "allOf": [
            {"$ref": "#/components/schemas/CompactionArchiveMetadata"},
            {
                "type": "object",
                "required": ["messages"],
                "properties": {
                    "messages": {"type": "array", "items": {"type": "object"}}
                }
            }
        ]
    })
}
