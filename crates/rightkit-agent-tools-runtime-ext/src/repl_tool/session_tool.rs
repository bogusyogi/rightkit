// `repl` — evaluate snippets in a persistent language REPL session.
//
// Keep a session map keyed by id. Ops: start(lang), eval(id, code), status,
// reset(id), close(id).
// Use tokio process for subprocess management (python, node).

use super::helpers::available_languages;
use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_sandbox::execution::ManagedChild;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite, BufReader};

pub(super) const MAX_ARTIFACT_SCAN_FILES: usize = 2_000;
pub(super) const MAX_REPL_ARTIFACTS: usize = 20;
/// One REPL protocol frame is a single JSON line; bound it so a runaway
/// helper response cannot grow the session's memory without limit.
pub(super) const MAX_REPL_FRAME_BYTES: usize = 4 * 1024 * 1024;

pub struct ReplTool {
    pub(super) sessions: Arc<tokio::sync::Mutex<HashMap<String, ReplSession>>>,
}

pub(super) struct ReplSession {
    pub(super) id: String,
    pub(super) language: String,
    pub(super) workspace_root: PathBuf,
    pub(super) process: Box<dyn ManagedChild>,
    pub(super) stdin: Pin<Box<dyn AsyncWrite + Send>>,
    pub(super) stdout: BufReader<Pin<Box<dyn AsyncRead + Send>>>,
    pub(super) next_request_id: u64,
}

impl ReplTool {
    pub fn new() -> Self {
        Self {
            sessions: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        }
    }
}

impl Default for ReplTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for ReplTool {
    fn name(&self) -> &str {
        "repl"
    }

    fn is_read_only(&self) -> bool {
        false
    }

    /// Code runs with the rights of an interpreter, so auto-safe mode asks for it as it does for
    /// one in the shell. Without a class it was allowed there without a card.
    fn capability_class_for(&self, args: &Value) -> Option<rightkit_agent_policy::CapabilityClass> {
        (args["operation"].as_str() == Some("eval"))
            .then_some(rightkit_agent_policy::CapabilityClass::ProcessControl)
    }

    /// REPL sessions spawn interpreter child processes, so admission must go
    /// through the existing child-process resource authority.
    fn process_resource_kind(
        &self,
    ) -> Option<rightkit_agent_engine_runtime_resources::ResourceKind> {
        Some(rightkit_agent_engine_runtime_resources::ResourceKind::ChildProcess)
    }

    fn description(&self) -> &str {
        "Evaluate code snippets in persistent REPL sessions. Ops: start(language), eval(session_id, code), status([session_id]), reset(session_id), close(session_id). Languages: only runtimes resolvable on this host are advertised (python, node). Fail: unsupported language, session not found."
    }

    fn input_schema(&self) -> Value {
        let mut schema = json!({
            "type": "object",
            "required": ["operation"],
            "properties": {
                "operation": {
                    "type": "string",
                    "enum": ["start", "eval", "status", "reset", "close"],
                    "description": "Operation to perform"
                },
                "language": {
                    "type": "string",
                    "enum": available_languages(),
                    "description": "Programming language for start operation (only runtimes resolvable on this host are listed)"
                },
                "session_id": {
                    "type": "string",
                    "description": "Session ID for eval, status, reset, and close operations"
                },
                "code": {
                    "type": "string",
                    "description": "Code to evaluate (eval operation)"
                }
            }
        });
        if crate::tool_options::repl_eval_timeout() {
            schema["properties"]["timeout_ms"] = json!({
                "type": "integer",
                "description": "Eval time limit in milliseconds (default 10000, max 300000); on expiry the evaluation is interrupted and the session keeps its variables"
            });
        }
        schema
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let operation = match args["operation"].as_str() {
            Some(op) => op,
            None => return ToolResult::error("Missing required argument: operation"),
        };

        match operation {
            "start" => {
                let language = match args["language"].as_str() {
                    Some(l) => l,
                    None => return ToolResult::error("Missing language for start"),
                };
                if let Some(message) = ctx.nonlocal_execution_backend_error("repl") {
                    return ToolResult::error(message);
                }
                if let Some(message) = ctx.unenforced_network_profile_error("repl") {
                    return ToolResult::error(message);
                }
                if crate::tool_options::refuse_unenforced_resource_limits() {
                    if let Some(message) = ctx.unenforced_resource_limits_error("repl") {
                        return ToolResult::error(message);
                    }
                }
                self.start_session(language, ctx).await
            }
            "eval" => {
                let session_id = match args["session_id"].as_str() {
                    Some(s) => s,
                    None => return ToolResult::error("Missing session_id for eval"),
                };
                let code = match args["code"].as_str() {
                    Some(c) => c,
                    None => return ToolResult::error("Missing code for eval"),
                };
                let timeout_ms = if crate::tool_options::repl_eval_timeout() {
                    match args.get("timeout_ms") {
                        None | Some(Value::Null) => Some(10_000),
                        Some(value) => match value.as_u64() {
                            Some(ms) if ms > 0 => Some(ms.min(300_000)),
                            _ => {
                                return ToolResult::error(
                                    "invalid_request: timeout_ms must be a positive whole number of milliseconds (max 300000)",
                                )
                            }
                        },
                    }
                } else {
                    None
                };
                self.eval_code(session_id, code, timeout_ms).await
            }
            "status" => {
                let session_id = args["session_id"].as_str();
                self.status(session_id).await
            }
            "reset" => {
                let session_id = match args["session_id"].as_str() {
                    Some(s) => s,
                    None => return ToolResult::error("Missing session_id for reset"),
                };
                self.reset_session(session_id, ctx).await
            }
            "close" => {
                let session_id = match args["session_id"].as_str() {
                    Some(s) => s,
                    None => return ToolResult::error("Missing session_id for close"),
                };
                self.close_session(session_id).await
            }
            other => ToolResult::error(format!("Unknown operation: {}", other)),
        }
    }
}

#[cfg(test)]
mod repl_session_tests {
    use super::*;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};

    #[tokio::test]
    async fn repl_start_rejects_nonlocal_execution_backend_before_host_spawn() {
        let tool = ReplTool::new();
        let workspace = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            workspace.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
        .with_execution_backend("missing-backend");

        let result = tool
            .execute(json!({"operation": "start", "language": "python"}), &ctx)
            .await;

        assert!(result.is_error);
        assert!(
            result
                .content
                .contains("repl executionBackend 'missing-backend'"),
            "{}",
            result.content
        );
        assert!(
            tool.sessions.lock().await.is_empty(),
            "non-local REPL backend must not create a host process session"
        );
    }

    #[tokio::test]
    async fn repl_start_rejects_restricted_network_profile_before_host_spawn() {
        let tool = ReplTool::new();
        let workspace = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            workspace.path(),
            PermissionMode::Bypass,
            WorkspaceTrust::Trusted,
        )
        .with_execution_backend("local")
        .with_execution_network_profile("egress-restricted");

        let result = tool
            .execute(json!({"operation": "start", "language": "python"}), &ctx)
            .await;

        assert!(result.is_error);
        assert!(
            result
                .content
                .contains("repl networkProfile 'egress-restricted'"),
            "{}",
            result.content
        );
        assert!(
            tool.sessions.lock().await.is_empty(),
            "restricted network REPL must not create a host process session"
        );
    }

    #[tokio::test]
    async fn test_unsupported_language() {
        let tool = ReplTool::new();
        let workspace = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            workspace.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );

        let result = tool
            .execute(json!({"operation": "start", "language": "rust"}), &ctx)
            .await;

        assert!(result.is_error);
    }

    #[tokio::test]
    async fn test_eval_nonexistent_session() {
        let tool = ReplTool::new();
        let workspace = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(
            "test",
            workspace.path(),
            PermissionMode::Plan,
            WorkspaceTrust::Trusted,
        );

        let result = tool
            .execute(
                json!({"operation": "eval", "session_id": "nonexistent", "code": "print('hi')"}),
                &ctx,
            )
            .await;

        assert!(result.is_error);
    }
}
