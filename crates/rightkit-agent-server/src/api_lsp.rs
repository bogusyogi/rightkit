use axum::{
    extract::Query,
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::get,
    Router,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::path::Path;

use rightkit_agent_coding_tools::lsp_tool::{
    load_lsp_workspace_config, lsp_status, save_lsp_settings, LspSettingsChange, LspWorkspaceServer,
};

use crate::api::DaemonState;
use crate::api_permissions::enforce_trusted_source_authority;

pub fn lsp_routes() -> Router<DaemonState> {
    Router::new().route("/lsp", get(get_lsp_handler).put(save_lsp_handler))
}

pub(crate) fn lsp_openapi_components() -> Map<String, Value> {
    let mut schemas = Map::new();
    schemas.insert(
        "SaveLspServer".to_string(),
        json!({
            "type": "object",
            "required": ["language", "extensions", "serverPath", "serverArgs"],
            "properties": {
                "language": {"type": "string"},
                "extensions": {"type": "array", "items": {"type": "string"}},
                "serverPath": {"type": "string"},
                "serverArgs": {"type": "array", "items": {"type": "string"}},
                "approved": {"type": "boolean"}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "LspServerStatus".to_string(),
        json!({
            "type": "object",
            "required": [
                "language",
                "executable",
                "extensions",
                "serverArgs",
                "source",
                "available"
            ],
            "properties": {
                "language": {"type": "string"},
                "executable": {"type": "string"},
                "extensions": {"type": "array", "items": {"type": "string"}},
                "configuredPath": {"type": ["string", "null"]},
                "discoveredPath": {"type": ["string", "null"]},
                "effectivePath": {"type": ["string", "null"]},
                "serverArgs": {"type": "array", "items": {"type": "string"}},
                "source": {"type": "string"},
                "available": {"type": "boolean"}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "LspStatusView".to_string(),
        json!({
            "type": "object",
            "required": ["workspaceRoot", "configPath", "fallbackEnabled", "discoveredAllowed", "servers"],
            "properties": {
                "workspaceRoot": {"type": "string"},
                "configPath": {"type": "string"},
                "fallbackEnabled": {"type": "boolean"},
                "discoveredAllowed": {"type": "boolean"},
                "configError": {"type": ["string", "null"]},
                "servers": {
                    "type": "array",
                    "items": {"$ref": "#/components/schemas/LspServerStatus"}
                }
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "SaveLspConfigRequest".to_string(),
        json!({
            "type": "object",
            "required": ["workspaceRoot"],
            "properties": {
                "workspaceRoot": {"type": "string"},
                "servers": {
                    "type": ["array", "null"],
                    "items": {"$ref": "#/components/schemas/SaveLspServer"}
                },
                "allowDiscovered": {"type": ["boolean", "null"]}
            },
            "additionalProperties": false
        }),
    );
    schemas
}

pub(crate) fn lsp_openapi_request_schema(method: &str, path: &str) -> Option<Value> {
    match (method, path) {
        ("put", "/lsp") => Some(json!({"$ref": "#/components/schemas/SaveLspConfigRequest"})),
        _ => None,
    }
}

pub(crate) fn lsp_openapi_response_schema(method: &str, path: &str) -> Option<Value> {
    match (method, path) {
        ("get", "/lsp") | ("put", "/lsp") => {
            Some(json!({"$ref": "#/components/schemas/LspStatusView"}))
        }
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LspQuery {
    pub workspace_root: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveLspConfigRequest {
    pub workspace_root: String,
    /// The new content of `lsp.json`; absent leaves the file alone.
    #[serde(default)]
    pub servers: Option<Vec<SaveLspServer>>,
    /// Allow language servers found on `PATH` in this workspace; absent leaves it as it is.
    #[serde(default)]
    pub allow_discovered: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveLspServer {
    #[serde(flatten)]
    pub server: LspWorkspaceServer,
    /// The user approved this entry. False by default: the form is filled from the workspace's file.
    #[serde(default)]
    pub approved: bool,
}

async fn get_lsp_handler(
    Query(query): Query<LspQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let workspace = query.workspace_root.trim();
    if workspace.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let status = lsp_status(Path::new(workspace));
    Ok(Json(
        serde_json::to_value(status).unwrap_or(serde_json::Value::Null),
    ))
}

async fn save_lsp_handler(
    headers: HeaderMap,
    Json(body): Json<SaveLspConfigRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    enforce_trusted_source_authority(&headers)?;
    let workspace = body.workspace_root.trim();
    let entries = body.servers.as_deref().unwrap_or_default();
    if workspace.is_empty()
        || entries.iter().any(|entry| {
            entry.server.language.trim().is_empty() || entry.server.server_path.trim().is_empty()
        })
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let change = LspSettingsChange {
        approved: entries
            .iter()
            .filter(|entry| entry.approved)
            .map(|entry| entry.server.clone())
            .collect(),
        servers: body
            .servers
            .as_ref()
            .map(|entries| entries.iter().map(|entry| entry.server.clone()).collect()),
        allow_discovered: body.allow_discovered,
    };
    if let Err(error) = load_lsp_workspace_config(Path::new(workspace)) {
        tracing::warn!(%error, "LSP settings were not saved");
        return Err(StatusCode::CONFLICT);
    }
    save_lsp_settings(Path::new(workspace), &change).map_err(|error| {
        tracing::warn!(%error, "LSP settings were not saved");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    let status = lsp_status(Path::new(workspace));
    Ok(Json(
        serde_json::to_value(status).unwrap_or(serde_json::Value::Null),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_approved_only_when_the_request_says_so() {
        let body: SaveLspConfigRequest = serde_json::from_value(json!({
            "workspaceRoot": "/work",
            "servers": [
                {"language": "a", "extensions": [], "serverPath": "/bin/a", "serverArgs": []},
                {"language": "b", "extensions": [], "serverPath": "/bin/b", "serverArgs": [], "approved": true}
            ]
        }))
        .expect("request");
        let approved: Vec<bool> = body
            .servers
            .expect("servers")
            .iter()
            .map(|entry| entry.approved)
            .collect();
        assert_eq!(approved, [false, true]);
        assert_eq!(body.allow_discovered, None);
    }
}
