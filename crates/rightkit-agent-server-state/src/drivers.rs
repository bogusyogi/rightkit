//! Capability schemas, governed execution and CLI profiles shared by the daemon and HTTP handlers.

use crate::api::{DaemonState, DriverToolRequest};
use rightkit_agent_coding_tools::{ToolRegistry, ToolResult};
use rightkit_agent_engine_protocol::ToolCall;
use serde_json::{json, Value};

#[path = "cli_profiles.rs"]
mod cli_profiles;
pub use cli_profiles::*;

pub const SPECIAL_TOOLS: &[&str] = &[
    "memory_recall",
    "delegate_task",
    "delegate_parallel",
    "verify",
];

pub const DRIVER_BLOCKED_TOOLS: &[&str] = &[
    "spawn_subagent",
    "send_message",
    "team_create",
    "team_delete",
    "followup_subagent",
    "wait_for_subagents",
    "interrupt_subagent",
];

pub async fn governed_tool_call(
    state: &impl crate::session_control::DaemonHandle,
    session_id: &str,
    call_id: String,
    name: String,
    arguments: Value,
) -> ToolResult {
    let state = crate::session_control::Daemon::daemon(state);
    let Some(live) = state.get_session(session_id) else {
        return ToolResult::error("session is no longer live");
    };
    let Some(tx) = &live.driver_tool_tx else {
        return ToolResult::error("governed session executor is unavailable");
    };
    let (response, receiver) = tokio::sync::oneshot::channel();
    let call = ToolCall {
        extra_content: None,
        id: format!("driver:{session_id}:{call_id}"),
        name,
        arguments_json: arguments.to_string(),
    };
    if tx
        .send(DriverToolRequest {
            call,
            permission_only: false,
            details: None,
            response,
        })
        .await
        .is_err()
    {
        return ToolResult::error("governed session executor stopped");
    }
    receiver
        .await
        .unwrap_or_else(|_| ToolResult::error("governed session executor dropped its result"))
}

pub fn capability_schema(registry: &ToolRegistry, name: &str) -> Option<Value> {
    match name {
        "memory_recall" => Some(json!({
            "name": name,
            "description": "Recall durable memory from Membrane for this workspace. Every item is unverified: Membrane stores no memory provenance yet.",
            "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}, "limit": {"type": "integer", "minimum": 1, "maximum": 10}}, "required": ["query"]},
            "annotations": capability_annotations(true),
        })),
        "delegate_task" => Some(json!({
            "name": name,
            "description": format!("Delegate one bounded task to a {}-managed model/agent.", crate::host_identity::app()),
            "inputSchema": delegate_task_schema(false),
            "annotations": capability_annotations(false),
        })),
        "delegate_parallel" => Some(json!({
            "name": name,
            "description": format!("Delegate 1-4 independent tasks through {} in parallel.", crate::host_identity::app()),
            "inputSchema": {"type": "object", "properties": {"tasks": {"type": "array", "minItems": 1, "maxItems": 4, "items": delegate_task_schema(true)}}, "required": ["tasks"]},
            "annotations": capability_annotations(false),
        })),
        "verify" => Some(json!({
            "name": name,
            "description": format!("Run a verification command through {}'s governed shell and emit typed verification evidence.", crate::host_identity::app()),
            "inputSchema": {"type": "object", "properties": {"command": {"type": "string"}, "timeout_ms": {"type": "integer", "minimum": 1, "maximum": 300000}}, "required": ["command"], "additionalProperties": false},
            "annotations": capability_annotations(false),
        })),
        _ => registry.get(name).map(|tool| {
            json!({
                "name": tool.name(),
                "description": tool.description(),
                "inputSchema": tool.input_schema(),
                "annotations": capability_annotations(false),
            })
        }),
    }
}

pub fn delegate_task_schema(_parallel_item: bool) -> Value {
    json!({
        "type": "object",
        "properties": {
            "role": {"type": "string"},
            "task": {"type": "string"},
            "providerHint": {"type": "string", "description": "Optional CLI provider hint (for example codex or claude)."},
            "modelHint": {"type": "string", "description": "Optional model hint for providerHint."},
            "maxTurns": {"type": "integer", "minimum": 1},
            "runtime": {"type": "object", "description": "Legacy nested runtime selector; providerHint/modelHint are preferred."},
            "continuity": {"type": "object"}
        },
        "required": ["role", "task"]
    })
}

pub fn capability_annotations(read_only: bool) -> Value {
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": false,
        "idempotentHint": read_only,
        "openWorldHint": false,
    })
}
