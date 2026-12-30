//! What crosses the tool surface. Every tool answers one [`ToolOutcome`]: a status, identifiers, and
//! at most redacted connector output, a receipt view, this agent's grants or what a grant gives: a local proxy's
//! address and token, a short-lived token minted for the agent, or an approved command's output. There is no field
//! that carries a stored credential or a raw vault payload, and the engine's answers are parsed into
//! these types so a field this crate does not name is dropped, not forwarded.

use std::fmt;

use rightkit_mcp::ToolResult;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroizing;

/// The status of a tool call: the CLI output contract of `04_Agent_Access.md` section 6, plus the
/// outcomes only a connector call can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Ok,
    ApprovalRequired,
    Denied,
    /// The vault is locked or the engine cannot be reached. Retrying is the caller's choice.
    Unavailable,
    Expired,
    InvalidRequest,
    /// The service answered with a non-2xx status.
    UpstreamError,
    /// Timeout, connection failure, forbidden destination, redirect or oversized response.
    TransportFailure,
    /// The response was not the declared shape.
    ResponseRejected,
    /// `cancel_request` withdrew a pending request.
    Cancelled,
    /// The call never reported back: the service may have acted. Do not repeat it blind.
    UnknownOutcome,
}

impl ToolStatus {
    /// Is the call an MCP tool error? An approval that is still pending and a clean cancel are not.
    pub fn is_error(self) -> bool {
        !matches!(
            self,
            ToolStatus::Ok | ToolStatus::ApprovalRequired | ToolStatus::Cancelled
        )
    }
}

/// Drop control characters and cut to `max` characters. Applied to every string the engine supplies.
pub(crate) fn bounded(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// A service alias this principal has been granted, with the typed actions allowed on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub alias: String,
    pub connector: String,
    pub actions: Vec<String>,
    /// Unix seconds at which the earliest-expiring grant on this alias lapses, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
}

impl ServiceInfo {
    pub(crate) fn cleaned(self) -> ServiceInfo {
        ServiceInfo {
            alias: bounded(&self.alias, 64),
            connector: bounded(&self.connector, 64),
            actions: self
                .actions
                .iter()
                .take(64)
                .map(|a| bounded(a, 64))
                .collect(),
            expires_at: self.expires_at,
        }
    }
}

/// One of this agent's grants. It names what may be done, never the credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantInfo {
    pub grant_id: String,
    pub service: String,
    #[serde(rename = "use")]
    pub use_kind: String,
    #[serde(default)]
    pub tier: u8,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub methods: Vec<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub expires_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_seconds: Option<u64>,
    #[serde(default)]
    pub uses_left: u64,
    #[serde(default)]
    pub active: bool,
}

impl GrantInfo {
    pub(crate) fn cleaned(self) -> GrantInfo {
        let words = |list: Vec<String>, max: usize| -> Vec<String> {
            list.iter().take(16).map(|w| bounded(w, max)).collect()
        };
        GrantInfo {
            grant_id: bounded(&self.grant_id, 128),
            service: bounded(&self.service, 64),
            use_kind: bounded(&self.use_kind, 16),
            host: bounded(&self.host, 253),
            methods: words(self.methods, 8),
            paths: words(self.paths, 512),
            command: self.command.map(|c| bounded(&c, 4000)),
            ..self
        }
    }
}

/// The redacted audit receipt of one call. It names the principal, the operation, the target, the
/// decision, the time and the outcome category. It never holds a grant ID, a parameter value, a
/// header, a body or an environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptView {
    pub receipt_id: String,
    pub request_id: String,
    pub task_id: String,
    pub principal_id: String,
    /// The service alias the agent named.
    pub service: String,
    pub connector: String,
    pub action: String,
    /// The exact host the call reached, empty when it never got as far as a plan.
    pub target: String,
    pub method: String,
    pub path: String,
    /// `allow`, `approval_required` or `deny:<reason>`. Never the grant behind an allow.
    pub decision: Option<String>,
    pub status: ToolStatus,
    pub http_status: Option<u16>,
    /// Unix seconds.
    pub at: u64,
}

impl ReceiptView {
    pub(crate) fn cleaned(self) -> ReceiptView {
        ReceiptView {
            receipt_id: bounded(&self.receipt_id, 128),
            request_id: bounded(&self.request_id, 128),
            task_id: bounded(&self.task_id, 128),
            principal_id: bounded(&self.principal_id, 128),
            service: bounded(&self.service, 64),
            connector: bounded(&self.connector, 64),
            action: bounded(&self.action, 64),
            target: bounded(&self.target, 253),
            method: bounded(&self.method, 16),
            path: bounded(&self.path, 512),
            decision: self.decision.map(|d| bounded(&d, 64)),
            status: self.status,
            http_status: self.http_status,
            at: self.at,
        }
    }
}

/// The one answer shape of every tool. Absent fields are left out of the JSON.
#[derive(Clone, Serialize, Deserialize)]
pub struct ToolOutcome {
    pub status: ToolStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// One of a fixed set of codes. Present when `status` is not `ok`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// Fixed explanatory text from the connector for a refused request, never an agent's or a
    /// service's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<String>,
    /// Unix seconds at which a pending request or a grant lapses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// The allow-listed, redacted subset of a service's response. `service_call` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// True when a list in `result`, or a command's output, was cut at its bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// `list_services` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub services: Option<Vec<ServiceInfo>>,
    /// `receipt_get` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<ReceiptView>,
    /// The grant to use: `grant_request` and `auth_status`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<String>,
    /// Six digits the owner's prompt shows too. Tell them to the user while a request waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// `grant_list` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grants: Option<Vec<GrantInfo>>,
    /// `grant_show` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<GrantInfo>,
    /// `grant_proxy`: the loopback address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// `grant_proxy`: the host the proxy forwards to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// `grant_proxy`: the proxy's own token. `grant_token`: the minted short-lived token. Never a stored secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// `grant_token`: when the minted token lapses, as the service wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_expires_at: Option<String>,
    /// `grant_run`. Absent when a signal or the time limit ended the command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timed_out: Option<bool>,
    /// `grant_fill`: the field was filled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filled: Option<bool>,
    /// Set to `true` when the caller sent an `idempotency_key`: the engine runs a call at most once
    /// per key, so a repeated key never re-runs it (it answers `duplicate_key`). It does not replay
    /// the first result, and an ambiguous outcome of a mutating call is still the owner's decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_honoured: Option<bool>,
}

impl ToolOutcome {
    pub fn new(status: ToolStatus) -> ToolOutcome {
        ToolOutcome {
            status,
            request_id: None,
            error_code: None,
            detail: None,
            receipt_id: None,
            expires_at: None,
            result: None,
            truncated: None,
            services: None,
            receipt: None,
            grant_id: None,
            code: None,
            grants: None,
            grant: None,
            address: None,
            host: None,
            token: None,
            token_expires_at: None,
            exit_code: None,
            stdout: None,
            stderr: None,
            timed_out: None,
            filled: None,
            idempotency_honoured: None,
        }
    }

    /// A refusal with one of the fixed codes.
    pub fn failure(status: ToolStatus, code: &str) -> ToolOutcome {
        let mut outcome = ToolOutcome::new(status);
        outcome.error_code = Some(code.to_string());
        outcome
    }

    /// The MCP result: the outcome as text and as structured content, an error unless the status
    /// is `ok`, `approval_required` or `cancelled`.
    pub fn into_tool_result(self) -> ToolResult {
        let is_error = self.status.is_error();
        match serde_json::to_value(&self) {
            Ok(value) => {
                let mut result = ToolResult::json(value);
                result.is_error = is_error;
                result
            }
            Err(_) => ToolResult::error("internal error"),
        }
    }
}

impl fmt::Debug for ToolOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolOutcome")
            .field("status", &self.status)
            .field("request_id", &self.request_id)
            .field("error_code", &self.error_code)
            .field("receipt_id", &self.receipt_id)
            .field("expires_at", &self.expires_at)
            .field("result", &self.result.as_ref().map(|_| "<hidden>"))
            .finish_non_exhaustive()
    }
}

/// The principal a session declares. It is a claim: the engine decides whether it is a paired,
/// active principal and whether the OS peer on the connection is the one it was paired with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDeclaration {
    pub principal_id: String,
    /// The agent harness, for the owner's approval dialog. Never authority.
    pub harness: Option<String>,
    token: Option<CapabilityToken>,
}

/// The environment variable the server reads the capability token from. Never an argument: every process of the
/// user can read a command line.
pub const TOKEN_ENV: &str = "RIGHTKIT_VAULT_MCP_TOKEN";

#[derive(Clone, PartialEq, Eq)]
struct CapabilityToken(Zeroizing<String>);

impl fmt::Debug for CapabilityToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl SessionDeclaration {
    pub fn new(principal_id: &str, harness: Option<&str>) -> SessionDeclaration {
        SessionDeclaration {
            principal_id: principal_id.to_string(),
            harness: harness.map(str::to_string),
            token: None,
        }
    }

    /// With the capability token the pairing issued. The engine refuses the session without it.
    #[must_use]
    pub fn with_token(mut self, token: &str) -> SessionDeclaration {
        self.token = Some(CapabilityToken(Zeroizing::new(token.to_string())));
        self
    }

    pub(crate) fn token(&self) -> Option<&str> {
        self.token.as_ref().map(|t| t.0.as_str())
    }

    pub fn check(&self) -> Result<(), crate::VaultMcpError> {
        let id_ok = crate::schema::is_ident(&self.principal_id, 128);
        let harness_ok = self
            .harness
            .as_deref()
            .is_none_or(|h| crate::schema::is_ident(h, 64));
        let token_ok = self.token().is_none_or(|t| crate::schema::is_ident(t, 128));
        if id_ok && harness_ok && token_ok {
            Ok(())
        } else {
            Err(crate::VaultMcpError::Declaration)
        }
    }

    /// The launch arguments of the server process: `--principal <id> [--harness <name>]`. The token is not one: it
    /// goes in [`TOKEN_ENV`].
    pub fn to_args(&self) -> Vec<String> {
        let mut args = vec!["--principal".to_string(), self.principal_id.clone()];
        if let Some(harness) = &self.harness {
            args.push("--harness".to_string());
            args.push(harness.clone());
        }
        args
    }

    /// Removes a program's own `name value` pair from `args`, ahead of [`from_args`](Self::from_args), and
    /// returns the value. A name without a value is refused.
    pub fn take_flag(
        args: &mut Vec<String>,
        name: &str,
    ) -> Result<Option<String>, crate::VaultMcpError> {
        let Some(at) = args.iter().position(|a| a == name) else {
            return Ok(None);
        };
        if at + 1 >= args.len() {
            return Err(crate::VaultMcpError::Declaration);
        }
        let value = args.remove(at + 1);
        args.remove(at);
        Ok(Some(value))
    }

    /// Parse [`to_args`](Self::to_args). Anything else is refused.
    pub fn from_args(args: &[String]) -> Result<SessionDeclaration, crate::VaultMcpError> {
        let mut principal = None;
        let mut harness = None;
        let mut it = args.iter();
        while let Some(flag) = it.next() {
            let value = it.next().ok_or(crate::VaultMcpError::Declaration)?;
            match flag.as_str() {
                "--principal" if principal.is_none() => principal = Some(value.clone()),
                "--harness" if harness.is_none() => harness = Some(value.clone()),
                _ => return Err(crate::VaultMcpError::Declaration),
            }
        }
        let declaration = SessionDeclaration {
            principal_id: principal.ok_or(crate::VaultMcpError::Declaration)?,
            harness,
            token: None,
        };
        declaration.check()?;
        Ok(declaration)
    }
}

#[cfg(test)]
mod flag_tests {
    use super::SessionDeclaration;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_program_flag_is_removed_with_its_value() {
        let mut args = words("--principal p --broker /state");
        let taken = SessionDeclaration::take_flag(&mut args, "--broker");
        assert!(matches!(taken, Ok(Some(value)) if value == "/state"));
        assert_eq!(args, words("--principal p"));
        assert!(matches!(
            SessionDeclaration::take_flag(&mut args, "--broker"),
            Ok(None)
        ));
    }

    #[test]
    fn a_program_flag_without_a_value_is_refused() {
        let mut args = words("--principal p --broker");
        assert!(SessionDeclaration::take_flag(&mut args, "--broker").is_err());
    }
}
