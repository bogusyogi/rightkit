//! The Rust SDK: the same typed tools, called from a program (CodeRight, Prana) over stdio.
//!
//! [`AgentClient`] starts the vault MCP server as a child process and speaks MCP to it with
//! `rightkit-mcp`'s stdio client. It is not a second implementation of anything: every call is a tool
//! call, so every decision is still made by the server's policy and the engine. It has no way to name
//! a principal beyond the launch declaration, no method that reads a credential, and no method that
//! approves.
//!
//! On connect it checks that the program it started offers exactly the pinned tools, so a wrong or
//! tampered server binary is refused before a call is made. Log the task ID, the operation and the
//! receipt ID from a [`ToolOutcome`]; do not feed `result` into memory or a graph layer.

use std::collections::BTreeMap;

use rightkit_mcp::{ClientOptions, McpClient, McpError, ServerSource, ServerSpec, TrustStore};
use serde_json::{json, Map, Value};

use crate::error::VaultMcpError;
use crate::schema::TOOL_NAMES;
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

/// `browser_login`: ask the trusted browser broker to sign in.
#[derive(Debug, Clone)]
pub struct BrowserLogin {
    pub service: String,
    pub session: String,
    pub task_id: String,
    pub reason: String,
}

/// `ssh_sign`: ask the signer to sign one prepared SSH challenge.
#[derive(Debug, Clone)]
pub struct SshSign {
    pub key: String,
    pub request_id: String,
    pub task_id: String,
}

/// A connection to a vault MCP server this process started.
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
        declaration.check()?;
        let mut env = BTreeMap::new();
        if let Some(token) = declaration.token() {
            env.insert(TOKEN_ENV.to_string(), token.to_string());
        }
        let spec = ServerSpec::Stdio {
            command: command.to_string(),
            args: declaration.to_args(),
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
        if names.as_slice() != TOOL_NAMES {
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

    pub fn browser_login(&self, login: &BrowserLogin) -> Result<ToolOutcome, VaultMcpError> {
        self.call(
            "browser_login",
            json!({
                "service": login.service,
                "session": login.session,
                "task_id": login.task_id,
                "reason": login.reason,
            }),
        )
    }

    pub fn cancel_request(&self, request_id: &str) -> Result<ToolOutcome, VaultMcpError> {
        self.call("cancel_request", json!({ "request_id": request_id }))
    }

    pub fn receipt_get(&self, receipt_id: &str) -> Result<ToolOutcome, VaultMcpError> {
        self.call("receipt_get", json!({ "receipt_id": receipt_id }))
    }

    pub fn ssh_sign(&self, sign: &SshSign) -> Result<ToolOutcome, VaultMcpError> {
        self.call(
            "ssh_sign",
            json!({
                "key": sign.key,
                "request_id": sign.request_id,
                "task_id": sign.task_id,
            }),
        )
    }
}
