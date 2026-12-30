//! The tools. [`VaultToolProvider`] is the `rightkit-mcp` tool provider behind the stdio server.
//!
//! Rules every tool follows:
//!
//! * The arguments are checked against the tool's own schema first (`schema::validate_args`), then
//!   by kind (aliases, IDs and targets have a closed charset). Nothing an agent sent reaches the
//!   engine before that.
//! * With an agent key ([`VaultToolProvider::with_key`]), every call after `hello` is signed over the challenge
//!   `hello` answered. A host that answers no challenge asks for no signature.
//! * No tool takes a principal. The principal is the one the session declared at `hello`, bound by the
//!   engine to the connection's OS peer. An agent cannot name another principal, and nothing here
//!   can approve: the engine's agent endpoint has no approval method and this crate cannot send one.
//! * The grant tools hand on what a grant gives (a proxy's address and token, a minted short-lived token, a
//!   command's output). None of those is a stored credential.
//! * This crate never holds a stored credential and has no way to ask for one. `service_call` is one engine
//!   call, `vault.agent.call`: the engine authorizes it with `policy::authorize` on its own clock and
//!   grants, reads the credential inside its own process, sends the request and answers with the
//!   redacted result and a receipt id. There is no release method.
//! * Every answer is a [`ToolOutcome`] built from typed fields. The engine's answers are parsed into
//!   types that name the fields kept, so a field this crate does not name is dropped, not forwarded;
//!   every string is bounded and every error code is one of a fixed set.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use rightkit_mcp::{
    McpError, RequestContext, Result as McpResult, ToolDescriptor, ToolProvider, ToolResult,
};
use rightkit_vault_agent::wire::AgentKey;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::{
    EngineFailure, EngineLink, METHOD_CALL, METHOD_GRANT_FILL, METHOD_GRANT_LIST,
    METHOD_GRANT_PROXY, METHOD_GRANT_REQUEST, METHOD_GRANT_RUN, METHOD_GRANT_SHOW,
    METHOD_GRANT_TOKEN, METHOD_HELLO, METHOD_RECEIPT, METHOD_REQUEST, METHOD_REQUEST_CANCEL,
    METHOD_REQUEST_STATUS, METHOD_SERVICES,
};
use crate::error::VaultMcpError;
use crate::schema::{is_ident, is_target, safe_name, validate_args, ToolCatalog};
use crate::types::bounded;
use crate::types::{
    GrantInfo, ReceiptView, ServiceInfo, SessionDeclaration, ToolOutcome, ToolStatus,
};

/// The longest grant an agent can ask for. The owner or the policy may shorten it.
const MAX_DURATION_SECONDS: u64 = 24 * 60 * 60;
/// The largest `result` forwarded to an agent, serialised. The engine already bounds it.
const MAX_RESULT_BYTES: usize = 512 * 1024;

/// The error codes an agent can be given. An engine code outside this set becomes the status's default.
const KNOWN_CODES: &[&str] = &[
    "denied",
    "rate_limited",
    "too_many_pending",
    "invalid",
    "duplicate_key",
    "key_reuse",
    "expired",
    "secret_unavailable",
    "upstream_error",
    "transport",
    "response_rejected",
    "withheld",
    "unavailable",
    "unknown_outcome",
    "too_many_keys",
    "repair_required",
    "user_required",
    "confirmed_per_call",
    "no_destination",
];

/// The most of one stream of a command's output, in bytes, that is forwarded.
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

/// What each `use` of `grant_request` takes beside the common arguments, and which of those it needs.
const GRANT_USES: &[(&str, &[&str], &str)] = &[
    ("call", &["operation", "target"], "operation"),
    (
        "proxy",
        &["host", "methods", "paths", "auth_header", "auth_prefix"],
        "paths",
    ),
    ("token", &["permissions", "repositories"], "permissions"),
    ("run", &["command"], "command"),
    ("fill", &["host", "target"], "target"),
];
const GRANT_COMMON: &[&str] = &[
    "service",
    "use",
    "task_id",
    "reason",
    "duration_seconds",
    "idle_seconds",
    "uses",
];

/// A refusal is boxed: a `ToolOutcome` is large, and most calls succeed.
type Refused = Box<ToolOutcome>;

type Out = Result<ToolOutcome, Refused>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn invalid() -> ToolOutcome {
    ToolOutcome::failure(ToolStatus::InvalidRequest, "invalid")
}

fn transport() -> ToolOutcome {
    ToolOutcome::failure(ToolStatus::TransportFailure, "transport")
}

fn engine_outcome(failure: EngineFailure) -> ToolOutcome {
    let (status, code) = match failure {
        EngineFailure::ApprovalRequired => (ToolStatus::ApprovalRequired, "approval_required"),
        EngineFailure::Denied | EngineFailure::NotGranted => (ToolStatus::Denied, "denied"),
        EngineFailure::Expired => (ToolStatus::Expired, "expired"),
        EngineFailure::Unavailable => (ToolStatus::Unavailable, "unavailable"),
        EngineFailure::Invalid => (ToolStatus::InvalidRequest, "invalid"),
        EngineFailure::UnknownRequest => (ToolStatus::InvalidRequest, "unknown_request"),
        EngineFailure::HostIdentity => (ToolStatus::Unavailable, "host_identity"),
        EngineFailure::Transport => (ToolStatus::TransportFailure, "transport"),
        EngineFailure::SessionLost => (ToolStatus::Unavailable, "session_lost"),
        EngineFailure::Halted => (ToolStatus::Denied, "halted"),
        EngineFailure::RateLimited => (ToolStatus::Unavailable, "rate_limited"),
        EngineFailure::TokenRequired => (ToolStatus::Denied, "token_required"),
        EngineFailure::RePairRequired => (ToolStatus::Denied, "re_pair_required"),
        EngineFailure::Unsigned => (ToolStatus::Denied, "unsigned"),
        EngineFailure::Suspended => (ToolStatus::Denied, "suspended"),
        EngineFailure::RepairRequired => (ToolStatus::Denied, "repair_required"),
        EngineFailure::OutsideGrant => (ToolStatus::Denied, "outside_grant"),
        EngineFailure::NoFiller => (ToolStatus::Unavailable, "no_filler"),
        EngineFailure::Upstream => (ToolStatus::UpstreamError, "upstream_error"),
    };
    ToolOutcome::failure(status, code)
}

fn code_for(status: ToolStatus) -> &'static str {
    match status {
        ToolStatus::Denied => "denied",
        ToolStatus::Expired => "expired",
        ToolStatus::Unavailable => "unavailable",
        ToolStatus::InvalidRequest => "invalid",
        ToolStatus::UpstreamError => "upstream_error",
        ToolStatus::TransportFailure => "transport",
        ToolStatus::ResponseRejected => "response_rejected",
        ToolStatus::UnknownOutcome => "unknown_outcome",
        ToolStatus::Ok | ToolStatus::ApprovalRequired | ToolStatus::Cancelled => "none",
    }
}

/// The engine's code if it is one of the fixed set, else the status's default.
fn fixed_code(engine: Option<&str>, status: ToolStatus) -> String {
    match engine {
        Some(code) if KNOWN_CODES.contains(&code) => code.to_string(),
        _ => code_for(status).to_string(),
    }
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn ident_arg<'a>(args: &'a Value, key: &str, max: usize) -> Result<&'a str, Refused> {
    match text(args, key) {
        Some(value) if is_ident(value, max) => Ok(value),
        _ => Err(Box::new(invalid())),
    }
}

fn params_from(value: Option<&Value>) -> Result<BTreeMap<String, String>, Refused> {
    let mut out = BTreeMap::new();
    let Some(value) = value else {
        return Ok(out);
    };
    let object = value.as_object().ok_or_else(invalid)?;
    for (name, value) in object {
        let rendered = match value {
            Value::String(s) => s.clone(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.to_string(),
            _ => return Err(Box::new(invalid())),
        };
        out.insert(name.clone(), rendered);
    }
    Ok(out)
}

/// What the engine answers to a request, a status poll or a cancel.
#[derive(Deserialize)]
struct RequestAnswer {
    #[serde(default)]
    request_id: Option<String>,
    status: ToolStatus,
    #[serde(default)]
    expires_at: Option<u64>,
    #[serde(default)]
    receipt_id: Option<String>,
    #[serde(default)]
    error_code: Option<String>,
    #[serde(default)]
    grant_id: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

fn answer_outcome(reply: Value, allowed: &[ToolStatus]) -> ToolOutcome {
    let Ok(answer) = serde_json::from_value::<RequestAnswer>(reply) else {
        return transport();
    };
    if !allowed.contains(&answer.status) {
        return transport();
    }
    let mut outcome = ToolOutcome::new(answer.status);
    outcome.request_id = answer.request_id.filter(|id| is_ident(id, 128));
    outcome.receipt_id = answer.receipt_id.filter(|id| is_ident(id, 128));
    outcome.expires_at = answer.expires_at;
    outcome.grant_id = answer.grant_id.filter(|id| is_ident(id, 128));
    outcome.code = answer
        .code
        .filter(|c| c.len() == 6 && c.bytes().all(|b| b.is_ascii_digit()));
    if answer.status == ToolStatus::ApprovalRequired && outcome.request_id.is_none() {
        return transport();
    }
    if answer.status.is_error() {
        outcome.error_code = Some(fixed_code(answer.error_code.as_deref(), answer.status));
    }
    outcome
}

/// What the engine answers to `vault.agent.hello`. Whatever else it says is dropped.
#[derive(Deserialize)]
struct HelloAnswer {
    principal_id: String,
    /// What this connection's requests are signed over. Absent from a host that asks for no signature.
    #[serde(default)]
    challenge: Option<String>,
}

/// The redacted result the engine sends back for a call.
#[derive(Deserialize)]
struct CallResult {
    value: Value,
    #[serde(default)]
    truncated: bool,
}

/// What the engine answers to `vault.agent.call`.
#[derive(Deserialize)]
struct CallAnswer {
    status: ToolStatus,
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    receipt_id: Option<String>,
    #[serde(default)]
    error_code: Option<String>,
    #[serde(default)]
    expires_at: Option<u64>,
    #[serde(default)]
    result: Option<CallResult>,
}

/// One engine session: the principal the engine bound to the connection of `generation`.
struct Session {
    generation: u64,
    principal_id: String,
    challenge: Option<String>,
    /// The last `seq` signed. Held across each call, so signed requests arrive in the order of their `seq`.
    seq: Mutex<u64>,
}

/// The typed tools of `schemas/mcp-tools.json` over an engine link.
pub struct VaultToolProvider {
    catalog: ToolCatalog,
    engine: Arc<dyn EngineLink>,
    declaration: SessionDeclaration,
    key: Option<Arc<AgentKey>>,
    session: Mutex<Option<Arc<Session>>>,
}

impl VaultToolProvider {
    pub fn new(
        engine: Arc<dyn EngineLink>,
        declaration: SessionDeclaration,
    ) -> Result<Self, VaultMcpError> {
        declaration.check()?;
        Ok(VaultToolProvider {
            catalog: ToolCatalog::load()?,
            engine,
            declaration,
            key: None,
            session: Mutex::new(None),
        })
    }

    /// Sign every request after `hello` with this agent's key.
    pub fn with_key(mut self, key: Arc<AgentKey>) -> Self {
        self.key = Some(key);
        self
    }

    pub fn catalog(&self) -> &ToolCatalog {
        &self.catalog
    }

    /// The session of the live connection. A new connection says hello again; the engine then
    /// binds the declared principal to the connection's OS peer, or refuses.
    fn session(&self) -> Result<Arc<Session>, EngineFailure> {
        let generation = self.engine.open()?;
        let mut slot = lock(&self.session);
        if let Some(session) = slot.as_ref() {
            if session.generation == generation {
                return Ok(Arc::clone(session));
            }
        }
        *slot = None;
        let reply = self.engine.call(
            generation,
            METHOD_HELLO,
            json!({
                "principal_id": self.declaration.principal_id,
                "principal_token": self.declaration.token(),
                "harness": self.declaration.harness,
                "client": concat!("rightkit-vault-mcp/", env!("CARGO_PKG_VERSION")),
            }),
        )?;
        let hello: HelloAnswer =
            serde_json::from_value(reply).map_err(|_| EngineFailure::Transport)?;
        if hello.principal_id != self.declaration.principal_id {
            return Err(EngineFailure::Denied);
        }
        let session = Arc::new(Session {
            generation,
            principal_id: hello.principal_id,
            challenge: hello.challenge.filter(|c| !c.is_empty() && c.len() <= 512),
            seq: Mutex::new(0),
        });
        *slot = Some(Arc::clone(&session));
        Ok(session)
    }

    fn open_session(&self) -> Result<Arc<Session>, Refused> {
        self.session()
            .map_err(|failure| Box::new(engine_outcome(failure)))
    }

    fn forget(&self, generation: u64) {
        let mut slot = lock(&self.session);
        if slot.as_ref().is_some_and(|s| s.generation == generation) {
            *slot = None;
        }
    }

    fn ask(&self, session: &Session, method: &str, mut params: Value) -> Result<Value, Refused> {
        let mut seq = lock(&session.seq);
        if let (Some(key), Some(challenge)) = (&self.key, &session.challenge) {
            *seq += 1;
            key.sign(&session.principal_id, challenge, *seq, method, &mut params);
        }
        match self.engine.call(session.generation, method, params) {
            Ok(value) => Ok(value),
            Err(failure) => {
                if failure == EngineFailure::SessionLost {
                    self.forget(session.generation);
                }
                Err(Box::new(engine_outcome(failure)))
            }
        }
    }

    fn tool_list_services(&self, args: &Value) -> Out {
        let filter = match text(args, "service_filter") {
            Some(f) if is_ident(f, 64) => Some(f),
            Some(_) => return Err(Box::new(invalid())),
            None => None,
        };
        let session = self.open_session()?;
        let reply = self.ask(&session, METHOD_SERVICES, json!({ "filter": filter }))?;

        #[derive(Deserialize)]
        struct Answer {
            #[serde(default)]
            services: Vec<ServiceInfo>,
        }
        let answer: Answer = serde_json::from_value(reply).map_err(|_| transport())?;
        let mut services: Vec<ServiceInfo> = answer
            .services
            .into_iter()
            .take(256)
            .map(ServiceInfo::cleaned)
            .collect();
        if let Some(prefix) = filter {
            services.retain(|s| s.alias.starts_with(prefix));
        }
        let mut outcome = ToolOutcome::new(ToolStatus::Ok);
        outcome.services = Some(services);
        Ok(outcome)
    }

    fn tool_auth_request(&self, args: &Value) -> Out {
        let service = ident_arg(args, "service", 64)?;
        let operation = ident_arg(args, "operation", 64)?;
        let task_id = ident_arg(args, "task_id", 128)?;
        let reason = text(args, "reason").ok_or_else(invalid)?;
        let target = match text(args, "target") {
            Some(t) if is_target(t) => Some(t),
            Some(_) => return Err(Box::new(invalid())),
            None => None,
        };
        let duration = match args.get("duration_seconds") {
            Some(v) => Some(v.as_u64().ok_or_else(invalid)?.min(MAX_DURATION_SECONDS)),
            None => None,
        };
        let session = self.open_session()?;
        // No `plan`: the engine builds the plan from its own connector table; an agent never names a host.
        let reply = self.ask(
            &session,
            METHOD_REQUEST,
            json!({
                "service": service,
                "operation": operation,
                "target": target,
                "task_id": task_id,
                "reason": reason,
                "duration_seconds": duration,
            }),
        )?;
        Ok(answer_outcome(
            reply,
            &[
                ToolStatus::Ok,
                ToolStatus::ApprovalRequired,
                ToolStatus::Denied,
                ToolStatus::InvalidRequest,
                ToolStatus::Unavailable,
            ],
        ))
    }

    fn tool_auth_status(&self, args: &Value) -> Out {
        let request_id = ident_arg(args, "request_id", 128)?;
        let session = self.open_session()?;
        let reply = self.ask(
            &session,
            METHOD_REQUEST_STATUS,
            json!({ "request_id": request_id }),
        )?;
        let mut outcome = answer_outcome(
            reply,
            &[
                ToolStatus::Ok,
                ToolStatus::ApprovalRequired,
                ToolStatus::Denied,
                ToolStatus::Expired,
                ToolStatus::Cancelled,
            ],
        );
        if outcome.request_id.is_none() && outcome.status != ToolStatus::TransportFailure {
            outcome.request_id = Some(request_id.to_string());
        }
        Ok(outcome)
    }

    fn tool_cancel_request(&self, args: &Value) -> Out {
        let request_id = ident_arg(args, "request_id", 128)?;
        let session = self.open_session()?;
        let reply = self.ask(
            &session,
            METHOD_REQUEST_CANCEL,
            json!({ "request_id": request_id }),
        )?;
        let mut outcome = answer_outcome(
            reply,
            &[
                ToolStatus::Cancelled,
                ToolStatus::Ok,
                ToolStatus::Denied,
                ToolStatus::Expired,
            ],
        );
        if outcome.request_id.is_none() && outcome.status != ToolStatus::TransportFailure {
            outcome.request_id = Some(request_id.to_string());
        }
        Ok(outcome)
    }

    fn tool_receipt_get(&self, args: &Value) -> Out {
        let receipt_id = ident_arg(args, "receipt_id", 128)?;
        let session = self.open_session()?;
        let reply = self.ask(
            &session,
            METHOD_RECEIPT,
            json!({ "receipt_id": receipt_id }),
        )?;
        let view: ReceiptView = serde_json::from_value(reply).map_err(|_| transport())?;
        let view = view.cleaned();
        // Only this principal's own receipts, whatever the engine sent.
        if view.principal_id != session.principal_id || view.receipt_id != receipt_id {
            return Err(Box::new(ToolOutcome::failure(ToolStatus::Denied, "denied")));
        }
        let mut outcome = ToolOutcome::new(ToolStatus::Ok);
        outcome.receipt_id = Some(view.receipt_id.clone());
        outcome.receipt = Some(view);
        Ok(outcome)
    }

    fn tool_grant_request(&self, args: &Value) -> Out {
        ident_arg(args, "service", 64)?;
        ident_arg(args, "task_id", 128)?;
        let kind = text(args, "use").ok_or_else(invalid)?;
        let (_, takes, needs) = GRANT_USES
            .iter()
            .find(|(name, _, _)| *name == kind)
            .ok_or_else(invalid)?;
        let given = args.as_object().ok_or_else(invalid)?;
        // An argument of another use is refused, not dropped: the agent would think it was asked for.
        let fits = given
            .keys()
            .all(|k| GRANT_COMMON.contains(&k.as_str()) || takes.contains(&k.as_str()));
        // A typed call is one request: it has no idle limit and no number of uses to ask for.
        let counted = given.contains_key("idle_seconds") || given.contains_key("uses");
        if !fits || !given.contains_key(*needs) || (kind == "call" && counted) {
            return Err(Box::new(invalid()));
        }
        let session = self.open_session()?;
        let reply = self.ask(&session, METHOD_GRANT_REQUEST, args.clone())?;
        Ok(answer_outcome(
            reply,
            &[
                ToolStatus::Ok,
                ToolStatus::ApprovalRequired,
                ToolStatus::Denied,
                ToolStatus::InvalidRequest,
                ToolStatus::Unavailable,
            ],
        ))
    }

    fn tool_grant_list(&self) -> Out {
        #[derive(Deserialize)]
        struct Answer {
            grants: Vec<GrantInfo>,
        }
        let session = self.open_session()?;
        let reply = self.ask(&session, METHOD_GRANT_LIST, json!({}))?;
        let answer: Answer = serde_json::from_value(reply).map_err(|_| transport())?;
        let mut outcome = ToolOutcome::new(ToolStatus::Ok);
        outcome.grants = Some(
            answer
                .grants
                .into_iter()
                .take(256)
                .map(GrantInfo::cleaned)
                .collect(),
        );
        Ok(outcome)
    }

    /// The tools that name one grant: the engine's answer and the grant's id.
    fn on_grant(&self, args: &Value, method: &str) -> Result<(Value, String), Refused> {
        let grant_id = ident_arg(args, "grant_id", 128)?.to_string();
        let mut params = json!({ "grant_id": grant_id });
        if method == METHOD_GRANT_FILL {
            let target = text(args, "target")
                .filter(|t| is_target(t))
                .ok_or_else(invalid)?;
            params["target"] = json!(target);
        }
        let session = self.open_session()?;
        Ok((self.ask(&session, method, params)?, grant_id))
    }

    fn tool_grant_show(&self, args: &Value) -> Out {
        let (reply, grant_id) = self.on_grant(args, METHOD_GRANT_SHOW)?;
        let grant: GrantInfo = serde_json::from_value(reply).map_err(|_| transport())?;
        if grant.grant_id != grant_id {
            return Err(Box::new(transport()));
        }
        let mut outcome = ToolOutcome::new(ToolStatus::Ok);
        outcome.grant = Some(grant.cleaned());
        Ok(outcome)
    }

    fn tool_grant_proxy(&self, args: &Value) -> Out {
        #[derive(Deserialize)]
        struct Answer {
            status: ToolStatus,
            address: String,
            token: String,
            host: String,
            expires_at: u64,
        }
        let (reply, grant_id) = self.on_grant(args, METHOD_GRANT_PROXY)?;
        let answer: Answer = serde_json::from_value(reply).map_err(|_| transport())?;
        // Only an address on this machine: the agent is about to send requests there.
        let loopback = answer
            .address
            .strip_prefix("http://127.0.0.1:")
            .is_some_and(|port| port.parse::<u16>().is_ok_and(|p| p != 0));
        if answer.status != ToolStatus::Ok || !loopback || !is_ident(&answer.token, 128) {
            return Err(Box::new(transport()));
        }
        let mut outcome = ToolOutcome::new(ToolStatus::Ok);
        outcome.grant_id = Some(grant_id);
        outcome.address = Some(answer.address);
        outcome.token = Some(answer.token);
        outcome.host = Some(bounded(&answer.host, 253));
        outcome.expires_at = Some(answer.expires_at);
        Ok(outcome)
    }

    fn tool_grant_token(&self, args: &Value) -> Out {
        #[derive(Deserialize)]
        struct Answer {
            status: ToolStatus,
            token: String,
            token_expires_at: String,
        }
        let (reply, grant_id) = self.on_grant(args, METHOD_GRANT_TOKEN)?;
        let answer: Answer = serde_json::from_value(reply).map_err(|_| transport())?;
        let printable =
            answer.token.len() <= 4096 && answer.token.bytes().all(|b| b.is_ascii_graphic());
        if answer.status != ToolStatus::Ok || answer.token.is_empty() || !printable {
            return Err(Box::new(transport()));
        }
        let mut outcome = ToolOutcome::new(ToolStatus::Ok);
        outcome.grant_id = Some(grant_id);
        outcome.token = Some(answer.token);
        outcome.token_expires_at = Some(bounded(&answer.token_expires_at, 40));
        Ok(outcome)
    }

    fn tool_grant_run(&self, args: &Value) -> Out {
        #[derive(Deserialize)]
        struct Answer {
            status: ToolStatus,
            exit_code: Option<i32>,
            // Absent unless the owner allowed this command's output.
            #[serde(default)]
            stdout: Option<String>,
            #[serde(default)]
            stderr: Option<String>,
            #[serde(default)]
            truncated: Option<bool>,
            timed_out: bool,
        }
        let (reply, grant_id) = self.on_grant(args, METHOD_GRANT_RUN)?;
        let answer: Answer = serde_json::from_value(reply).map_err(|_| transport())?;
        if answer.status != ToolStatus::Ok {
            return Err(Box::new(transport()));
        }
        let long =
            |text: &Option<String>| text.as_ref().is_some_and(|t| t.len() > MAX_OUTPUT_BYTES);
        if long(&answer.stdout) || long(&answer.stderr) {
            return Err(Box::new(ToolOutcome::failure(
                ToolStatus::ResponseRejected,
                "response_rejected",
            )));
        }
        let mut outcome = ToolOutcome::new(ToolStatus::Ok);
        outcome.grant_id = Some(grant_id);
        outcome.exit_code = answer.exit_code;
        outcome.stdout = answer.stdout;
        outcome.stderr = answer.stderr;
        outcome.truncated = answer.truncated;
        outcome.timed_out = Some(answer.timed_out);
        Ok(outcome)
    }

    fn tool_grant_fill(&self, args: &Value) -> Out {
        let (reply, grant_id) = self.on_grant(args, METHOD_GRANT_FILL)?;
        if reply.get("status").and_then(Value::as_str) != Some("filled") {
            return Err(Box::new(transport()));
        }
        let mut outcome = ToolOutcome::new(ToolStatus::Ok);
        outcome.grant_id = Some(grant_id);
        outcome.filled = Some(true);
        Ok(outcome)
    }

    /// One engine call. The engine authorizes, reads the credential in its own process, sends the
    /// request and answers with the redacted result; nothing here ever sees a credential.
    fn tool_service_call(&self, args: &Value) -> Out {
        let service = ident_arg(args, "service", 64)?;
        let action = ident_arg(args, "action", 64)?;
        let task_id = ident_arg(args, "task_id", 128)?;
        let idempotency_key = match text(args, "idempotency_key") {
            Some(k) if is_ident(k, 128) => Some(k),
            Some(_) => return Err(Box::new(invalid())),
            None => None,
        };
        let params = params_from(args.get("params"))?;
        let session = self.open_session()?;
        let reply = self.ask(
            &session,
            METHOD_CALL,
            json!({
                "service": service,
                "action": action,
                "args": params,
                "task_id": task_id,
                "idempotency_key": idempotency_key,
            }),
        )?;
        let answer: CallAnswer = serde_json::from_value(reply).map_err(|_| transport())?;
        if answer.status == ToolStatus::Cancelled {
            return Err(Box::new(transport()));
        }
        let mut outcome = ToolOutcome::new(answer.status);
        outcome.request_id = answer.request_id.filter(|id| is_ident(id, 128));
        outcome.receipt_id = answer.receipt_id.filter(|id| is_ident(id, 128));
        outcome.expires_at = answer.expires_at;
        if answer.status.is_error() {
            outcome.error_code = Some(fixed_code(answer.error_code.as_deref(), answer.status));
        }
        match answer.status {
            ToolStatus::Ok => {
                let Some(result) = answer.result else {
                    return Err(Box::new(transport()));
                };
                if result.value.to_string().len() > MAX_RESULT_BYTES {
                    return Err(Box::new(ToolOutcome::failure(
                        ToolStatus::ResponseRejected,
                        "response_rejected",
                    )));
                }
                outcome.result = Some(result.value);
                outcome.truncated = Some(result.truncated);
            }
            ToolStatus::ApprovalRequired if outcome.request_id.is_none() => {
                return Err(Box::new(transport()));
            }
            _ => {}
        }
        if idempotency_key.is_some() {
            outcome.idempotency_honoured = Some(true);
        }
        Ok(outcome)
    }
}

impl ToolProvider for VaultToolProvider {
    fn list(&self) -> Vec<ToolDescriptor> {
        self.catalog.descriptors().to_vec()
    }

    /// The definition file's own payload, byte for byte.
    fn list_tools(&self, _request: &Value, _context: &RequestContext) -> McpResult<Value> {
        Ok(self.catalog.raw().clone())
    }

    fn call(&self, name: &str, args: Value) -> McpResult<ToolResult> {
        let descriptor = self
            .catalog
            .get(name)
            .ok_or_else(|| McpError::ToolNotFound(safe_name(name)))?;
        if let Err(reason) = validate_args(&descriptor.input_schema, &args) {
            return Err(McpError::Rpc {
                code: -32602,
                message: format!("invalid params: {reason}"),
            });
        }
        let outcome = match name {
            "list_services" => self.tool_list_services(&args),
            "auth_request" => self.tool_auth_request(&args),
            "auth_status" => self.tool_auth_status(&args),
            "service_call" => self.tool_service_call(&args),
            "cancel_request" => self.tool_cancel_request(&args),
            "receipt_get" => self.tool_receipt_get(&args),
            "grant_request" => self.tool_grant_request(&args),
            "grant_list" => self.tool_grant_list(),
            "grant_show" => self.tool_grant_show(&args),
            "grant_proxy" => self.tool_grant_proxy(&args),
            "grant_token" => self.tool_grant_token(&args),
            "grant_run" => self.tool_grant_run(&args),
            "grant_fill" => self.tool_grant_fill(&args),
            _ => return Err(McpError::ToolNotFound(safe_name(name))),
        };
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(outcome) => *outcome,
        };
        Ok(outcome.into_tool_result())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::classify;
    use rightkit_daemon::ServiceError;

    /// The words `rightkit-vault-agent` publishes reach the agent as they are: none of them reads
    /// as a network fault, a malformed request or a final denial.
    #[test]
    fn the_engines_vocabulary_is_not_rewritten() {
        for (code, status) in [
            ("unknown_outcome", ToolStatus::UnknownOutcome),
            ("confirmed_per_call", ToolStatus::InvalidRequest),
            ("too_many_keys", ToolStatus::Unavailable),
            ("repair_required", ToolStatus::Denied),
            ("user_required", ToolStatus::Denied),
        ] {
            let reply = json!({ "status": status, "error_code": code });
            let outcome = answer_outcome(reply, &[status]);
            assert_eq!(outcome.status, status, "{code}");
            assert_eq!(outcome.error_code.as_deref(), Some(code));
        }
        assert_eq!(
            serde_json::from_value::<ToolStatus>(json!("unknown_outcome")).ok(),
            Some(ToolStatus::UnknownOutcome)
        );
        for (code, status) in [
            ("halted", ToolStatus::Denied),
            ("rate_limited", ToolStatus::Unavailable),
            ("token_required", ToolStatus::Denied),
            ("re_pair_required", ToolStatus::Denied),
        ] {
            let outcome = engine_outcome(classify(&ServiceError::new(code, "")));
            assert_eq!(outcome.status, status, "{code}");
            assert_eq!(outcome.error_code.as_deref(), Some(code));
        }
    }

    /// Stands for the engine: it binds only a `hello` that carries the pairing's token.
    struct Paired;

    impl EngineLink for Paired {
        fn open(&self) -> Result<u64, EngineFailure> {
            Ok(1)
        }

        fn call(&self, _: u64, _: &str, params: Value) -> Result<Value, EngineFailure> {
            match params["principal_token"].as_str() {
                Some("at_right") => Ok(json!({ "principal_id": params["principal_id"] })),
                Some(_) => Err(EngineFailure::Denied),
                None => Err(EngineFailure::TokenRequired),
            }
        }
    }

    #[test]
    fn hello_carries_the_token_and_fails_without_the_right_one() -> Result<(), VaultMcpError> {
        let say = |declaration: SessionDeclaration| {
            VaultToolProvider::new(Arc::new(Paired), declaration)
                .map(|provider| provider.session().map(|_| ()))
        };
        let declared = || SessionDeclaration::new("ag_1", None);
        assert_eq!(say(declared())?, Err(EngineFailure::TokenRequired));
        assert_eq!(
            say(declared().with_token("at_wrong"))?,
            Err(EngineFailure::Denied)
        );
        assert_eq!(say(declared().with_token("at_right"))?, Ok(()));
        Ok(())
    }
}
