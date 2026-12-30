//! The Rust SDK: the same typed tools, called from a program (CodeRight, Prana) over stdio.
//!
//! [`AgentClient`] starts the vault MCP server as a child process and speaks MCP to it with
//! `rightkit-mcp`'s stdio client. It is not a second implementation of anything: every call is a tool
//! call, so every decision is still made by the server's policy and the engine. It has no way to name
//! a principal beyond the launch declaration, no method that reads a credential, and no method that
//! approves.
//!
//! On connect it checks that the program it started offers exactly the pinned tools, each with its
//! pinned definition, so a server of another version, or one whose tool definitions changed, is refused before a call
//! is made. It does not prove the binary: one that serves the true definitions passes. Log the task ID, the operation and the
//! receipt ID from a [`ToolOutcome`]; do not feed `result` into memory or a graph layer.

use std::collections::BTreeMap;
use std::path::Path;

use rightkit_mcp::{ClientOptions, McpClient, McpError, ServerSource, ServerSpec, TrustStore};
use serde_json::{json, Map, Value};

use crate::error::VaultMcpError;
use crate::schema::{definition_hash, pinned_hash, TOOL_NAMES};
use crate::types::{SessionDeclaration, ToolOutcome, TOKEN_ENV};

/// `auth_request`: ask the owner for a grant to use one service for one operation.
#[derive(Debug, Clone)]
pub struct AuthRequest {
    pub service: String,
    pub operation: String,
    pub target: Option<String>,
    pub task_id: String,
    /// Shown to the owner. Never used as authority.
    pub reason: String,
    pub duration_seconds: Option<u32>,
}

/// `service_call`: run one typed connector action.
#[derive(Debug, Clone)]
pub struct ServiceCall {
    pub service: String,
    pub action: String,
    /// Parameters as text; the connector's own parameter kinds decide what is valid.
    pub params: BTreeMap<String, String>,
    pub task_id: String,
    pub idempotency_key: Option<String>,
}

/// A connection to a vault MCP server this process started.
/// Longer than the engine lets a pinned command run.
const RUN_WAIT: std::time::Duration = std::time::Duration::from_secs(330);

pub struct AgentClient {
    client: McpClient,
}

impl AgentClient {
    /// Start `command` (the vault MCP server executable) declaring `declaration` as the
    /// principal, and check it offers exactly the pinned tools.
    pub fn launch(
        server_name: &str,
        command: &str,
        declaration: &SessionDeclaration,
    ) -> Result<Self, VaultMcpError> {
        Self::launch_with(server_name, command, declaration, ClientOptions::default())
    }

    /// As [`launch`](Self::launch) with explicit client options (timeouts, event sink).
    pub fn launch_with(
        server_name: &str,
        command: &str,
        declaration: &SessionDeclaration,
        options: ClientOptions,
    ) -> Result<Self, VaultMcpError> {
        Self::start(server_name, command, declaration, None, options)
    }

    /// As [`launch_with`](Self::launch_with), the server signing each request with the agent key in `key`.
    pub fn launch_signing(
        server_name: &str,
        command: &str,
        declaration: &SessionDeclaration,
        key: &Path,
        options: ClientOptions,
    ) -> Result<Self, VaultMcpError> {
        Self::start(server_name, command, declaration, Some(key), options)
    }

    fn start(
        server_name: &str,
        command: &str,
        declaration: &SessionDeclaration,
        key: Option<&Path>,
        options: ClientOptions,
    ) -> Result<Self, VaultMcpError> {
        declaration.check()?;
        let mut env = BTreeMap::new();
        if let Some(token) = declaration.token() {
            env.insert(TOKEN_ENV.to_string(), token.to_string());
        }
        let mut args = declaration.to_args();
        if let Some(key) = key {
            let key = key.to_str().ok_or(VaultMcpError::Declaration)?;
            args.extend(["--key".to_string(), key.to_string()]);
        }
        // `grant_run` waits for a command that may run five minutes: a shorter wait would end the server under it.
        let mut options = options;
        options.request_timeout = options.request_timeout.max(RUN_WAIT);
        let spec = ServerSpec::Stdio {
            command: command.to_string(),
            args,
            env,
            cwd: None,
        };
        // The server is the user's own configured program: exempt from the workspace trust gate.
        let client = McpClient::connect(
            server_name,
            &ServerSource::User,
            &TrustStore::new(),
            spec,
            options,
        )
        .map_err(|_| VaultMcpError::Server)?;
        let tools = client.list_tools().map_err(|_| VaultMcpError::Server)?;
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        let pinned = tools.iter().all(|tool| {
            serde_json::to_value(tool)
                .is_ok_and(|v| pinned_hash(&tool.name) == Some(definition_hash(&v).as_str()))
        });
        if names.as_slice() != TOOL_NAMES || !pinned {
            return Err(VaultMcpError::Protocol);
        }
        Ok(AgentClient { client })
    }

    fn call(&self, tool: &str, args: Value) -> Result<ToolOutcome, VaultMcpError> {
        let result = match self.client.call_tool(tool, args) {
            Ok(result) => result,
            Err(McpError::Rpc { .. }) | Err(McpError::ToolNotFound(_)) => {
                return Err(VaultMcpError::Rejected)
            }
            Err(_) => return Err(VaultMcpError::Server),
        };
        let structured = result.structured.ok_or(VaultMcpError::Protocol)?;
        if structured.get("denied").is_some() {
            return Err(VaultMcpError::Rejected);
        }
        serde_json::from_value(structured).map_err(|_| VaultMcpError::Protocol)
    }

    /// The service aliases this principal has been granted, with their typed actions.
    pub fn list_services(
        &self,
        service_filter: Option<&str>,
    ) -> Result<ToolOutcome, VaultMcpError> {
        let mut args = Map::new();
        if let Some(filter) = service_filter {
            args.insert("service_filter".into(), json!(filter));
        }
        self.call("list_services", Value::Object(args))
    }

    pub fn auth_request(&self, request: &AuthRequest) -> Result<ToolOutcome, VaultMcpError> {
        let mut args = Map::new();
        args.insert("service".into(), json!(request.service));
        args.insert("operation".into(), json!(request.operation));
        args.insert("task_id".into(), json!(request.task_id));
        args.insert("reason".into(), json!(request.reason));
        if let Some(target) = &request.target {
            args.insert("target".into(), json!(target));
        }
        if let Some(seconds) = request.duration_seconds {
            args.insert("duration_seconds".into(), json!(seconds));
        }
        self.call("auth_request", Value::Object(args))
    }

    /// Poll a pending request. Does not wait, and a denial is final.
    pub fn auth_status(&self, request_id: &str) -> Result<ToolOutcome, VaultMcpError> {
        self.call("auth_status", json!({ "request_id": request_id }))
    }

    pub fn service_call(&self, call: &ServiceCall) -> Result<ToolOutcome, VaultMcpError> {
        let mut args = Map::new();
        args.insert("service".into(), json!(call.service));
        args.insert("action".into(), json!(call.action));
        args.insert("task_id".into(), json!(call.task_id));
        args.insert("params".into(), json!(call.params));
        if let Some(key) = &call.idempotency_key {
            args.insert("idempotency_key".into(), json!(key));
        }
        self.call("service_call", Value::Object(args))
    }

    pub fn cancel_request(&self, request_id: &str) -> Result<ToolOutcome, VaultMcpError> {
        self.call("cancel_request", json!({ "request_id": request_id }))
    }

    pub fn receipt_get(&self, receipt_id: &str) -> Result<ToolOutcome, VaultMcpError> {
        self.call("receipt_get", json!({ "receipt_id": receipt_id }))
    }

    /// `grant_request`: the tool's own arguments, as its input schema names them.
    pub fn grant_request(&self, args: Value) -> Result<ToolOutcome, VaultMcpError> {
        self.call("grant_request", args)
    }

    pub fn grant_list(&self) -> Result<ToolOutcome, VaultMcpError> {
        self.call("grant_list", json!({}))
    }

    pub fn grant_show(&self, grant_id: &str) -> Result<ToolOutcome, VaultMcpError> {
        self.call("grant_show", json!({ "grant_id": grant_id }))
    }

    pub fn grant_proxy(&self, grant_id: &str) -> Result<ToolOutcome, VaultMcpError> {
        self.call("grant_proxy", json!({ "grant_id": grant_id }))
    }

    pub fn grant_token(&self, grant_id: &str) -> Result<ToolOutcome, VaultMcpError> {
        self.call("grant_token", json!({ "grant_id": grant_id }))
    }

    pub fn grant_run(&self, grant_id: &str) -> Result<ToolOutcome, VaultMcpError> {
        self.call("grant_run", json!({ "grant_id": grant_id }))
    }

    pub fn grant_fill(&self, grant_id: &str, target: &str) -> Result<ToolOutcome, VaultMcpError> {
        self.call(
            "grant_fill",
            json!({ "grant_id": grant_id, "target": target }),
        )
    }
}
