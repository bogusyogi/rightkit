use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{delete, get},
    Router,
};
use rightkit_agent_skills::{CommandAction, CommandResult};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::api::{lock_recover, CollaborationCtx};
use crate::api_permissions::enforce_trusted_source_authority;
use crate::api_stores::MessageHistoryRow;

/// Rows per GET /messages page when no limit is given; a larger limit is capped.
const DEFAULT_MESSAGE_PAGE: usize = 100;
const MAX_MESSAGE_PAGE: usize = 500;

pub fn coordination_routes() -> Router<CollaborationCtx> {
    Router::new()
        .route("/messages", get(list_messages_handler))
        .route("/teams", get(list_teams_handler))
        .route("/teams/{name}", delete(delete_team_handler))
}

pub fn coordination_openapi_components() -> Map<String, Value> {
    let mut schemas = Map::new();
    schemas.insert(
        "TeamDefinition".to_string(),
        json!({
            "type": "object",
            "required": ["name", "members"],
            "properties": {
                "name": {"type": "string"},
                "description": {"type": ["string", "null"]},
                "members": {"type": "array", "items": {"type": "string"}},
                "maxWorkers": {"type": ["integer", "null"], "minimum": 0},
                "budgetUsd": {"type": ["number", "null"]}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "TeamListResponse".to_string(),
        json!({
            "type": "object",
            "required": ["teamStorePath", "teams"],
            "properties": {
                "teamStorePath": {"type": "string"},
                "teams": {"type": "array", "items": {"$ref": "#/components/schemas/TeamDefinition"}}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "MessageHistoryRow".to_string(),
        json!({
            "type": "object",
            "required": [
                "id",
                "createdAt",
                "fromSessionId",
                "channel",
                "message",
                "deliveryStatus",
                "deliveredSessionIds"
            ],
            "properties": {
                "id": {"type": "string"},
                "createdAt": {"type": "string"},
                "fromSessionId": {"type": "string"},
                "targetSessionId": {"type": ["string", "null"]},
                "channel": {"type": "string"},
                "message": {"type": "string"},
                "deliveryStatus": {"type": "string"},
                "deliveredSessionIds": {"type": "array", "items": {"type": "string"}},
                "error": {"type": ["string", "null"]}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "MessageListResponse".to_string(),
        json!({
            "type": "object",
            "required": ["messageStorePath", "messages"],
            "properties": {
                "messageStorePath": {"type": "string"},
                "messages": {"type": "array", "items": {"$ref": "#/components/schemas/MessageHistoryRow"}},
                "total": {"type": "integer", "minimum": 0},
                "nextOffset": {"type": ["integer", "null"], "minimum": 0}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "DeleteTeamResponse".to_string(),
        json!({
            "type": "object",
            "required": ["deleted", "summary"],
            "properties": {
                "deleted": {"type": "boolean"},
                "summary": {"type": "object", "additionalProperties": true}
            },
            "additionalProperties": false
        }),
    );
    schemas
}

pub fn coordination_openapi_response_schema(method: &str, path: &str) -> Option<Value> {
    match (method, path) {
        ("get", "/teams") => Some(json!({"$ref": "#/components/schemas/TeamListResponse"})),
        ("get", "/messages") => Some(json!({"$ref": "#/components/schemas/MessageListResponse"})),
        ("delete", "/teams/{name}") => {
            Some(json!({"$ref": "#/components/schemas/DeleteTeamResponse"}))
        }
        _ => None,
    }
}

async fn list_teams_handler(State(state): State<CollaborationCtx>) -> Json<serde_json::Value> {
    // Also picks up teams another process saved since this one last read the file.
    crate::api_stores::refresh_team_store(&state.team_store_path, &state.live_teams);
    let mut teams: Vec<_> = lock_recover(&state.live_teams, "state.live_teams")
        .values()
        .cloned()
        .collect();
    teams.sort_by(|a, b| a.name.cmp(&b.name));
    Json(serde_json::json!({
        "teamStorePath": state.team_store_path,
        "teams": teams.iter().map(team_json).collect::<Vec<_>>(),
    }))
}

#[derive(Debug, Deserialize)]
struct MessagesQuery {
    limit: Option<usize>,
    offset: Option<usize>,
}

/// One newest-first page of the history: the total row count, the page's rows and the offset of
/// the next page (`None` on the last page).
fn message_page(
    held: &[MessageHistoryRow],
    limit: Option<usize>,
    offset: Option<usize>,
) -> (usize, Vec<MessageHistoryRow>, Option<usize>) {
    let mut messages: Vec<&MessageHistoryRow> = held.iter().collect();
    messages.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    let total = messages.len();
    let limit = limit
        .unwrap_or(DEFAULT_MESSAGE_PAGE)
        .clamp(1, MAX_MESSAGE_PAGE);
    let start = offset.unwrap_or(0).min(total);
    let page: Vec<MessageHistoryRow> = messages
        .into_iter()
        .skip(start)
        .take(limit)
        .cloned()
        .collect();
    let next = (start + page.len() < total).then_some(start + page.len());
    (total, page, next)
}

async fn list_messages_handler(
    State(state): State<CollaborationCtx>,
    Query(query): Query<MessagesQuery>,
) -> Json<serde_json::Value> {
    // Also picks up messages another process recorded since this one last read the file.
    crate::api_stores::refresh_message_history_store(
        &state.message_store_path,
        &state.message_history,
    );
    let (total, messages, next_offset) = {
        let held = lock_recover(&state.message_history, "state.message_history");
        message_page(&held, query.limit, query.offset)
    };
    Json(serde_json::json!({
        "messageStorePath": state.message_store_path,
        "messages": messages,
        "total": total,
        "nextOffset": next_offset,
    }))
}

async fn delete_team_handler(
    State(state): State<CollaborationCtx>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    match rightkit_agent_coding_tools::TeamDirectory::delete_team(
        state.control.team_directory(),
        name,
    )
    .await
    {
        Ok(summary) => Ok(Json(serde_json::json!({
            "deleted": true,
            "summary": summary,
        }))),
        Err(e) if e.contains("team not found") => Err(StatusCode::NOT_FOUND),
        Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

fn team_json(team: &rightkit_agent_coding_tools::TeamDefinition) -> serde_json::Value {
    serde_json::json!({
        "name": team.name,
        "description": team.description,
        "members": team.members,
        "maxWorkers": team.max_workers,
        "budgetUsd": team.budget_usd,
    })
}

pub fn render_teams_command(state: &CollaborationCtx) -> CommandResult {
    // Also picks up teams another process saved since this one last read the file.
    crate::api_stores::refresh_team_store(&state.team_store_path, &state.live_teams);
    let mut teams: Vec<_> = lock_recover(&state.live_teams, "state.live_teams")
        .values()
        .cloned()
        .collect();
    teams.sort_by(|a, b| a.name.cmp(&b.name));
    let mut output = format!(
        "**Teams:** {} definition{}\nStore: {}",
        teams.len(),
        if teams.len() == 1 { "" } else { "s" },
        state.team_store_path.display()
    );
    if teams.is_empty() {
        output.push_str("\nNo team definitions.");
    } else {
        output.push('\n');
        output.push_str(
            &teams
                .into_iter()
                .map(|team| {
                    let mut presets = Vec::new();
                    if let Some(max_workers) = team.max_workers {
                        presets.push(format!("maxWorkers={max_workers}"));
                    }
                    if let Some(budget_usd) = team.budget_usd {
                        presets.push(format!("budgetUsd={budget_usd:.2}"));
                    }
                    if presets.is_empty() {
                        format!("- {} ({})", team.name, team.members.join(", "))
                    } else {
                        format!(
                            "- {} ({}) [{}]",
                            team.name,
                            team.members.join(", "),
                            presets.join(", ")
                        )
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    command_ok(output)
}

pub fn render_messages_command(state: &CollaborationCtx) -> CommandResult {
    // Also picks up messages another process recorded since this one last read the file.
    crate::api_stores::refresh_message_history_store(
        &state.message_store_path,
        &state.message_history,
    );
    let (total, messages, _) = {
        let held = lock_recover(&state.message_history, "state.message_history");
        message_page(&held, None, None)
    };
    let mut output = format!(
        "**Messages:** {total} recorded\nStore: {}",
        state.message_store_path.display()
    );
    if messages.is_empty() {
        output.push_str("\nNo inter-session messages recorded.");
    } else {
        output.push('\n');
        output.push_str(
            &messages
                .into_iter()
                .take(10)
                .map(|m| {
                    format!(
                        "- {} -> {} [{}] {}",
                        m.from_session_id,
                        m.target_session_id.unwrap_or_else(|| "broadcast".into()),
                        m.channel,
                        m.message
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    command_ok(output)
}

fn command_ok(output: impl Into<String>) -> CommandResult {
    CommandResult {
        success: true,
        output: output.into(),
        action: CommandAction::None,
    }
}

#[cfg(test)]
mod message_page_tests {
    use super::*;

    fn row(n: usize) -> MessageHistoryRow {
        MessageHistoryRow {
            id: format!("m{n}"),
            created_at: format!("2026-01-01T00:00:{n:05}"),
            from_session_id: "s".into(),
            target_session_id: None,
            channel: "c".into(),
            message: "hi".into(),
            delivery_status: "delivered".into(),
            delivered_session_ids: Vec::new(),
            error: None,
        }
    }

    #[test]
    fn a_large_history_is_served_one_bounded_page_at_a_time() {
        let held: Vec<MessageHistoryRow> = (0..10_000).map(row).collect();
        let (total, page, next) = message_page(&held, None, None);
        assert_eq!(total, 10_000);
        assert_eq!(page.len(), DEFAULT_MESSAGE_PAGE);
        assert_eq!(page[0].id, "m9999");
        assert_eq!(next, Some(DEFAULT_MESSAGE_PAGE));
        let (_, last, end) = message_page(&held, Some(usize::MAX), Some(9_950));
        assert_eq!(last.len(), 50);
        assert_eq!(end, None);
        let (_, capped, _) = message_page(&held, Some(100_000), None);
        assert_eq!(capped.len(), MAX_MESSAGE_PAGE);
    }
}
