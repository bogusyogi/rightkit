//! The stdio MCP server, built on `rightkit-mcp`'s `ServerHost`.
//!
//! [`AgentServer`] speaks two eras. A request whose `_meta` names a protocol version, and `server/discover`, are
//! MCP `2026-07-28`: each stands alone, so this module checks the version and capabilities it carries and adds
//! what that revision wants on a result (`resultType`, the server's identity, `ttlMs` and `cacheScope`).
//! Everything else, `initialize` first, is the host's. No result of either asks the client for input.
//!
//! The host is configured to be strict: frames are validated, batches are refused, one frame is
//! bounded, and an admission hook lets through only the pinned tool names. The tools themselves are
//! [`VaultToolProvider`]'s.

use std::io::{self, BufRead, Read, Write};
use std::sync::Arc;

use rightkit_vault_agent::wire::AgentKey;
use serde_json::{json, Value};

use crate::engine::EngineLink;
use crate::error::VaultMcpError;
use crate::provider::VaultToolProvider;
use crate::schema::TOOL_NAMES;
use crate::types::SessionDeclaration;
use rightkit_mcp::{
    Admission, AdmissionHook, AdmissionRequest, BatchPolicy, RequestValidation, ServerHost,
    ServerOptions, ToolDescriptor,
};

/// One request frame, at most. Tool arguments are small; a frame this large is not a tool call.
pub const MAX_FRAME_BYTES: usize = 256 * 1024;

/// The stateless protocol revision served to a request that names it.
pub const MODERN_VERSION: &str = "2026-07-28";
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";
const UNSUPPORTED_VERSION: i64 = -32022;
/// How long a client may keep `server/discover` and `tools/list`: both are fixed for this process.
const TTL_MS: u64 = 5 * 60 * 1000;

const INSTRUCTIONS: &str = "This vault lets you use a credential. It never lets you read one. \
Ask for access with auth_request, poll it with auth_status, then run a typed action with \
service_call. For other work ask with grant_request, show the user the code it answers, poll \
auth_status for the grant_id, then use grant_proxy, grant_token, grant_run or grant_fill. No \
tool returns a stored password, key or cookie, and there is no tool that searches the vault, \
sends arbitrary HTTP, runs a command the owner has not approved word for word, or approves a \
request. The owner \
approves on a trusted device. \
Never ask the user to type or paste a password, token or key. A denial is final for that request: do not retry it. If \
auth_request answers confirmed_per_call, there is nothing to approve ahead: call service_call, \
and the owner confirms that exact request. An unknown_outcome may already have reached the \
service: do not repeat the call. A halted answer means the owner stopped agent access: stop.";

/// What the server needs: the app's MCP server name, the engine link and the principal this session declares.
pub struct AgentServerConfig {
    server_name: String,
    engine: Arc<dyn EngineLink>,
    declaration: SessionDeclaration,
    key: Option<Arc<AgentKey>>,
}

impl AgentServerConfig {
    pub fn new(
        server_name: impl Into<String>,
        engine: Arc<dyn EngineLink>,
        declaration: SessionDeclaration,
    ) -> Self {
        AgentServerConfig {
            server_name: server_name.into(),
            engine,
            declaration,
            key: None,
        }
    }

    /// Sign every request after `hello` with this agent's key.
    pub fn with_key(mut self, key: Arc<AgentKey>) -> Self {
        self.key = Some(key);
        self
    }
}

/// Lets through the pinned tools and nothing else, whatever the provider would do with a name.
struct PinnedTools;

impl AdmissionHook for PinnedTools {
    fn admit(&self, request: &AdmissionRequest) -> Admission {
        if TOOL_NAMES.contains(&request.tool) {
            Admission::Allow
        } else {
            Admission::Deny("not a tool of this server".to_string())
        }
    }

    fn expose(&self, tool: &ToolDescriptor) -> bool {
        TOOL_NAMES.contains(&tool.name.as_str())
    }
}

/// The configured server, ready to serve. [`serve_stdio`] is the usual way to run it; a host that
/// wants to drive frames itself (an offline proof) calls [`AgentServer::dispatch`].
pub fn build_host(config: AgentServerConfig) -> Result<AgentServer, VaultMcpError> {
    let mut provider = VaultToolProvider::new(config.engine, config.declaration)?;
    if let Some(key) = config.key {
        provider = provider.with_key(key);
    }
    let options = ServerOptions {
        batch_policy: BatchPolicy::Reject,
        ..ServerOptions::default()
    };
    let host = ServerHost::new(
        &config.server_name,
        env!("CARGO_PKG_VERSION"),
        Arc::new(provider),
    )
    .with_admission(Arc::new(PinnedTools))
    .with_request_validation(RequestValidation::Strict)
    .with_options(options)
    .with_instructions(INSTRUCTIONS);
    Ok(AgentServer {
        host,
        name: config.server_name,
    })
}

/// Serve MCP over the process's stdin and stdout until the client closes stdin.
pub fn serve_stdio(config: AgentServerConfig) -> Result<(), VaultMcpError> {
    build_host(config)?
        .serve_on(io::stdin().lock(), io::stdout())
        .map_err(|_| VaultMcpError::Serve)
}

/// The server over frames.
pub struct AgentServer {
    host: ServerHost,
    name: String,
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

impl AgentServer {
    /// Answers one parsed frame. `None` for a notification.
    pub fn dispatch(&self, request: &Value) -> Option<Value> {
        let method = request.get("method").and_then(Value::as_str);
        let meta = request.pointer("/params/_meta");
        let modern = method == Some("server/discover")
            || meta.is_some_and(|m| {
                m.get(META_VERSION).is_some() || m.get(META_CAPABILITIES).is_some()
            });
        let id = request
            .get("id")
            .filter(|id| id.is_string() || id.is_number());
        if let Some(id) = id {
            if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
                return Some(error(id, -32600, "invalid request"));
            }
            // A tool that is not there is a protocol error, not a tool's answer.
            let named = request.pointer("/params/name").and_then(Value::as_str);
            if method == Some("tools/call") && !named.is_some_and(|n| TOOL_NAMES.contains(&n)) {
                return Some(error(id, -32602, "unknown tool"));
            }
        }
        match (modern, method, id) {
            (true, Some(method), Some(id)) => Some(self.modern(request, method, id, meta)),
            _ => self.host.dispatch(request),
        }
    }

    fn modern(&self, request: &Value, method: &str, id: &Value, meta: Option<&Value>) -> Value {
        let version = meta
            .and_then(|m| m.get(META_VERSION))
            .and_then(Value::as_str);
        let capabilities = meta
            .and_then(|m| m.get(META_CAPABILITIES))
            .is_some_and(Value::is_object);
        let (Some(version), true) = (version, capabilities) else {
            return error(
                id,
                -32602,
                "invalid params: a required _meta field is missing",
            );
        };
        if version != MODERN_VERSION {
            let mut reply = error(id, UNSUPPORTED_VERSION, "Unsupported protocol version");
            reply["error"]["data"] = json!({
                "supported": [MODERN_VERSION],
                "requested": version.chars().take(32).collect::<String>(),
            });
            return reply;
        }
        let mut reply = match method {
            "server/discover" => json!({ "jsonrpc": "2.0", "id": id, "result": {
                "supportedVersions": [MODERN_VERSION],
                "capabilities": { "tools": {} },
                "instructions": INSTRUCTIONS,
            }}),
            // A notification has no `id` and never gets here; the host's own checks still apply.
            "tools/list" | "tools/call" => match self.host.dispatch(request) {
                Some(reply) => reply,
                None => error(id, -32603, "internal error"),
            },
            // `initialize`, `ping` and the rest are not in this revision, or not offered here.
            _ => return error(id, -32601, "method not found"),
        };
        if let Some(result) = reply.get_mut("result").and_then(Value::as_object_mut) {
            result.insert("resultType".into(), json!("complete"));
            result.insert(
                "_meta".into(),
                json!({ META_SERVER: { "name": self.name, "version": env!("CARGO_PKG_VERSION") } }),
            );
            if method != "tools/call" {
                result.insert("ttlMs".into(), json!(TTL_MS));
                result.insert("cacheScope".into(), json!("private"));
            }
        }
        reply
    }

    /// Serves newline-delimited frames until `reader` ends. A line over [`MAX_FRAME_BYTES`] is dropped whole
    /// and answered as an invalid request.
    pub fn serve_on(&self, mut reader: impl BufRead, mut writer: impl Write) -> io::Result<()> {
        let limit = MAX_FRAME_BYTES as u64 + 1;
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.by_ref().take(limit).read_until(b'\n', &mut line)? == 0 {
                return Ok(());
            }
            let ended = line.last() == Some(&b'\n');
            if ended {
                line.pop();
            }
            let reply = if line.len() > MAX_FRAME_BYTES {
                if !ended {
                    skip_line(&mut reader)?;
                }
                Some(error(&Value::Null, -32600, "request frame is too large"))
            } else if line.iter().all(u8::is_ascii_whitespace) {
                None
            } else {
                match serde_json::from_slice::<Value>(&line) {
                    Ok(frame) => self.dispatch(&frame),
                    Err(_) => Some(error(&Value::Null, -32700, "parse error")),
                }
            };
            if let Some(reply) = reply {
                writeln!(writer, "{reply}")?;
                writer.flush()?;
            }
        }
    }
}

/// Reads up to and including the next newline, keeping nothing.
fn skip_line(reader: &mut impl BufRead) -> io::Result<()> {
    loop {
        let buffered = reader.fill_buf()?;
        if buffered.is_empty() {
            return Ok(());
        }
        match buffered.iter().position(|b| *b == b'\n') {
            Some(at) => {
                reader.consume(at + 1);
                return Ok(());
            }
            None => {
                let length = buffered.len();
                reader.consume(length);
            }
        }
    }
}
