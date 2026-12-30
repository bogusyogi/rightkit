use axum::{http::StatusCode, response::Json, routing::get, Router};
use rightkit_agent_config::HostConfig;
pub(crate) use rightkit_agent_server_tools::profiles::*;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashSet;

use crate::api::DaemonState;

pub(crate) fn toolset_routes() -> Router<DaemonState> {
    Router::new()
        .route("/toolsets", get(list_toolsets_handler))
        .route("/toolsets/gateways", get(list_toolset_gateways_handler))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ToolGatewayStatus {
    id: String,
    name: String,
    toolset: String,
    description: String,
    status: String,
    provider: String,
    secret_status: String,
    tools: Vec<ToolGatewayToolStatus>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ToolGatewayToolStatus {
    id: String,
    available: bool,
}

async fn list_toolsets_handler() -> Json<Vec<ToolsetProfile>> {
    let config = rightkit_agent_config::ConfigLoader::new().load_files_default();
    Json(toolset_profiles_for_config(&config))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ToolGatewayStatusResponse {
    gateways: Vec<ToolGatewayStatus>,
}

async fn list_toolset_gateways_handler() -> Json<ToolGatewayStatusResponse> {
    let config = rightkit_agent_config::ConfigLoader::new().load_files_default();
    Json(ToolGatewayStatusResponse {
        gateways: tool_gateway_statuses(&config),
    })
}

pub(crate) fn toolset_openapi_components() -> Map<String, Value> {
    let mut schemas = Map::new();
    schemas.insert(
        "ToolsetProfile".to_string(),
        json!({
            "type": "object",
            "required": ["id", "name", "description", "allowedTools", "disallowedTools", "readOnly", "defaultBehavioralSkills"],
            "properties": {
                "id": {"type": "string"},
                "name": {"type": "string"},
                "description": {"type": "string"},
                "allowedTools": {"type": "array", "items": {"type": "string"}},
                "disallowedTools": {"type": "array", "items": {"type": "string"}},
                "readOnly": {"type": "boolean"},
                "defaultBehavioralSkills": {"type": "array", "items": {"type": "string"}}
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "ToolGatewayStatusResponse".to_string(),
        json!({
            "type": "object",
            "required": ["gateways"],
            "properties": {
                "gateways": {
                    "type": "array",
                    "items": {"$ref": "#/components/schemas/ToolGatewayStatus"}
                }
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "ToolGatewayStatus".to_string(),
        json!({
            "type": "object",
            "required": ["id", "name", "toolset", "description", "status", "provider", "secretStatus", "tools"],
            "properties": {
                "id": {"type": "string"},
                "name": {"type": "string"},
                "toolset": {"type": "string"},
                "description": {"type": "string"},
                "status": {"type": "string", "enum": ["ready", "degraded"]},
                "provider": {"type": "string"},
                "secretStatus": {"type": "string"},
                "tools": {
                    "type": "array",
                    "items": {"$ref": "#/components/schemas/ToolGatewayToolStatus"}
                }
            },
            "additionalProperties": false
        }),
    );
    schemas.insert(
        "ToolGatewayToolStatus".to_string(),
        json!({
            "type": "object",
            "required": ["id", "available"],
            "properties": {
                "id": {"type": "string"},
                "available": {"type": "boolean"}
            },
            "additionalProperties": false
        }),
    );
    schemas
}

pub(crate) fn toolsets_list_response_schema() -> Value {
    json!({"type": "array", "items": {"$ref": "#/components/schemas/ToolsetProfile"}})
}

pub(crate) fn toolset_gateways_response_schema() -> Value {
    json!({"$ref": "#/components/schemas/ToolGatewayStatusResponse"})
}

fn tool_gateway_statuses(config: &HostConfig) -> Vec<ToolGatewayStatus> {
    let available_tools = crate::session_tool_catalog::default_tool_capabilities()
        .into_iter()
        .map(|tool| tool.name)
        .collect::<HashSet<_>>();
    let web_provider = config
        .tools
        .web_search_provider
        .as_deref()
        .filter(|provider| !provider.trim().is_empty())
        .unwrap_or("default");
    vec![
        gateway_status(
            &available_tools,
            GatewayDescriptor {
                id: "research-gateway",
                name: "Research gateway",
                toolset: "research-gateway",
                description: "Read-only local, web, recursive-fetch, MCP discovery, and context helper tools.",
                provider: web_provider,
                secret_status: "not_required",
                tools: &[
                    "web_search",
                    "browser_fetch",
                    "recursive_fetch",
                    "research_report",
                    "list_mcp_tools",
                    "list_mcp_sources",
                    "list_mcp_resources",
                    "read_mcp_resource",
                    "context7",
                    "tool_search",
                ],
            },
        ),
        gateway_status(
            &available_tools,
            GatewayDescriptor {
                id: "web-research",
                name: "Web research",
                toolset: "safe-research",
                description: "Provider-backed web/search tools usable from safe research profiles.",
                provider: web_provider,
                secret_status: "not_required",
                tools: &[
                    "web_search",
                    "browser_fetch",
                    "recursive_fetch",
                    "research_report",
                ],
            },
        ),
        gateway_status(
            &available_tools,
            GatewayDescriptor {
                id: "mcp-discovery",
                name: "MCP discovery",
                toolset: "research-gateway",
                description: "Read-only MCP discovery and resource access without granting mutating MCP calls.",
                provider: "mcp",
                secret_status: "not_required",
                tools: &[
                    "list_mcp_tools",
                    "list_mcp_sources",
                    "list_mcp_resources",
                    "read_mcp_resource",
                ],
            },
        ),
    ]
}

/// One tool gateway as declared: its identity, the toolset it belongs to, the provider and
/// secret state it reports, and the tools it needs.
struct GatewayDescriptor<'a> {
    id: &'a str,
    name: &'a str,
    toolset: &'a str,
    description: &'a str,
    provider: &'a str,
    secret_status: &'a str,
    tools: &'a [&'a str],
}

fn gateway_status(
    available_tools: &HashSet<String>,
    descriptor: GatewayDescriptor<'_>,
) -> ToolGatewayStatus {
    let GatewayDescriptor {
        id,
        name,
        toolset,
        description,
        provider,
        secret_status,
        tools,
    } = descriptor;
    let tools = tools
        .iter()
        .map(|tool| ToolGatewayToolStatus {
            id: (*tool).to_string(),
            available: available_tools.contains(*tool),
        })
        .collect::<Vec<_>>();
    let status = if tools.iter().all(|tool| tool.available) {
        "ready"
    } else {
        "degraded"
    };
    ToolGatewayStatus {
        id: id.to_string(),
        name: name.to_string(),
        toolset: toolset.to_string(),
        description: description.to_string(),
        status: status.to_string(),
        provider: provider.to_string(),
        secret_status: secret_status.to_string(),
        tools,
    }
}

pub(crate) fn resolve_toolset_profile(id: &str) -> Result<ToolsetProfile, StatusCode> {
    builtin_toolset_profiles()
        .into_iter()
        .find(|profile| profile.id == id)
        .ok_or(StatusCode::BAD_REQUEST)
}

pub(crate) fn resolve_toolset_profile_with_config(
    id: &str,
    config: &HostConfig,
) -> Result<ToolsetProfile, StatusCode> {
    toolset_profiles_for_config(config)
        .into_iter()
        .find(|profile| profile.id == id)
        .ok_or(StatusCode::BAD_REQUEST)
}
