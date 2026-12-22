//! Local transport for the agent channel: the host's `agent_service` on
//! `rightkit-daemon`. One handler turns a frame into a [`Request`] and hands
//! it to the gate. The service is its own: it never reuses the QA control
//! service or the allowlist identities "right-qa" and "right-ctl". The caller
//! label is a claim only; identity is the pairing key the gate checks.
//!
//! Frame: method = the gate method, params = `{"key": <pairing key>,
//! "params": <method params>}`. Reply: the gate's JSON, success object or
//! `{"error":{"code","message"}}`. Requests are short; nothing long-lived.

use super::access::ConnAccess;
use super::approval::SystemClock;
use super::draft::DraftCreator;
use super::gate;
use super::outcome::{to_json, AgentError, Request};
use super::registry;
use crate::host::host;
use rightkit_daemon::{
    Allowlist, CallContext, Emit, FailLimiter, Handler, HostOptions, Hosted, ServiceConfig,
    ServiceError, Suite,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// A reply never exceeds this, well under rightkit-daemon's 16 MiB frame
/// (which drops an oversized response silently).
pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Method params are small (ids, a query, a cursor).
pub const MAX_PARAMS_BYTES: usize = 64 * 1024;
/// A `draft` carries a body of up to 200,000 characters (up to 4 bytes each).
pub const MAX_DRAFT_PARAMS_BYTES: usize = 1024 * 1024;

pub fn allowlist() -> Allowlist {
    // The only caller label allowed. A claim, not an identity.
    Allowlist::new().allow(host().services.agent_caller, gate::method_names())
}

fn error_json(code: &str, message: &str) -> Value {
    json!({"error": {"code": code, "message": message}})
}

/// Replace a reply that would not fit a frame with an `internal` error.
pub fn cap_response(v: Value, max: usize) -> Value {
    match serde_json::to_vec(&v) {
        Ok(bytes) if bytes.len() <= max => v,
        _ => error_json("internal", "Response too large."),
    }
}

/// Serve one frame. Failures to verify a key (unknown, revoked, missing or a
/// malformed frame) feed the limiter; a blocked caller is refused before the
/// gate runs and so writes no audit row. Also returns the id of an approval the
/// request created, so the handler can tell the user's window about it.
pub fn serve_full<A: ConnAccess>(
    access: &A,
    creator: &dyn DraftCreator,
    limiter: &Mutex<FailLimiter>,
    conn: u64,
    now: Instant,
    method: &str,
    frame_params: &Value,
) -> (Value, Option<String>) {
    let lock = || limiter.lock().unwrap_or_else(|e| e.into_inner());
    // The limiter may refuse a caller only once its key has failed to verify: a request
    // with a valid key is never checked against it, so failures by other callers cannot
    // reject it (rightkit-daemon `FailLimiter::refuses_unverified` contract).
    let blocked = || {
        (
            error_json("rate_limited", "Too many failed attempts. Try again later."),
            None,
        )
    };
    let key = frame_params.get("key").and_then(Value::as_str);
    let params = frame_params.get("params").cloned().unwrap_or(Value::Null);
    let cap = if method == "draft" {
        MAX_DRAFT_PARAMS_BYTES
    } else {
        MAX_PARAMS_BYTES
    };
    let too_big = serde_json::to_vec(&params).map_or(true, |b| b.len() > cap);
    let well_formed = frame_params.is_object() && !params.is_array() && !too_big;
    let (Some(key), true) = (key.filter(|k| !k.is_empty()), well_formed) else {
        // No usable key: nothing verified.
        if lock().refuses_unverified(conn, now) {
            return blocked();
        }
        lock().record_failure(conn, now);
        let refused =
            AgentError::BadRequest("A request needs a pairing key and object params.".into());
        return (to_json(&Err(refused)), None);
    };
    let verified = matches!(
        access.read(|c| registry::verify_key(c, key)),
        Ok(registry::Verified::Agent(_))
    );
    if !verified && lock().refuses_unverified(conn, now) {
        return blocked();
    }
    let req = Request {
        key: key.to_string(),
        method: method.to_string(),
        params,
    };
    let handled = gate::handle_full(access, creator, &SystemClock, &req);
    if matches!(handled.result, Err(AgentError::Unauthorised)) {
        lock().record_failure(conn, now);
    }
    let reply = cap_response(to_json(&handled.result), MAX_RESPONSE_BYTES);
    (reply, handled.new_approval)
}

/// The service configuration production hosts; tests host the same one.
pub fn config() -> ServiceConfig {
    let mut cfg = ServiceConfig::new(
        host().services.agent_service,
        host().services.agent_owner,
        50,
        host().identity.app_version,
        allowlist(),
    );
    cfg.takeover_timeout = std::time::Duration::from_secs(5);
    cfg
}

/// Where the handler gets its [`ConnAccess`] from: the core process state
/// (core_ipc agent_host) in production, a fake in tests. Everything else is shared.
pub trait AccessProvider: Send + Sync + 'static {
    type Access: ConnAccess;
    fn with_access<R>(&self, f: impl FnOnce(&Self::Access) -> R) -> R;
    /// Performs the network effect of a `draft` request, outside any database
    /// closure. Production: the app's Gmail path. Tests: a recording fake.
    fn drafts(&self) -> &dyn DraftCreator;
    /// A `send` created this pending approval: tell the user's window. The id
    /// only, never content. Default: nobody to tell.
    fn approval_created(&self, _approval_id: &str) {}
}

/// The one transport handler: the frame handler plus the failure limiter and its
/// per-connection cleanup.
pub struct ServiceHandler<P: AccessProvider> {
    provider: P,
    limiter: Mutex<FailLimiter>,
}

impl<P: AccessProvider> ServiceHandler<P> {
    pub fn new(provider: P) -> Self {
        ServiceHandler {
            provider,
            limiter: Mutex::new(FailLimiter::new()),
        }
    }
}

impl<P: AccessProvider> Handler for ServiceHandler<P> {
    fn call(
        &self,
        cx: &CallContext,
        method: &str,
        params: &Value,
        _emit: &Emit,
    ) -> Result<Value, ServiceError> {
        let conn = cx.conn_id();
        let (reply, created) = self.provider.with_access(|access| {
            serve_full(
                access,
                self.provider.drafts(),
                &self.limiter,
                conn,
                Instant::now(),
                method,
                params,
            )
        });
        if let Some(id) = created {
            self.provider.approval_created(&id);
        }
        Ok(reply)
    }

    fn connection_closed(&self, conn: u64) {
        let mut l = self.limiter.lock().unwrap_or_else(|e| e.into_inner());
        l.forget(conn, Instant::now());
    }
}

/// Where the service is hosted: the per-user suite. Shared by the shell's host and the core process's host
/// (engine-split Move 7): the agent client finds the service in the same suite
/// whichever process hosts it.
pub(crate) fn host_suite() -> Result<Suite, String> {
    // The same run-time decision as the data folder (`store_host::process_mode`): always `Mode::Release`
    // (the per-user suite from the OS account database, no environment read).
    let app = host().identity.app;
    let mode = crate::store_host::process_mode()
        .as_ref()
        .map_err(|e| e.to_string())?;
    rightkit_roots::mode::roots(&app, mode)
        .map(|r| r.suite)
        .map_err(|e| e.to_string())
}

/// Host the agent service over `provider` in [`host_suite`]. The core process
/// calls this with its own access (no window toolkit); the caller keeps the returned
/// handle alive for as long as the service should run.
pub(crate) fn host_with<P: AccessProvider>(provider: P) -> Result<Hosted, String> {
    let suite = host_suite()?;
    host_agent(&suite, Arc::new(ServiceHandler::new(provider))).map_err(|e| e.to_string())
}

/// Host the agent service with chunked calls off (`max_message(0)`): an untrusted
/// agent may send at most one daemon frame, never a multi-MiB assembled upload
/// parsed before the handler's own size limits run.
pub(crate) fn host_agent(
    suite: &Suite,
    handler: Arc<dyn Handler>,
) -> Result<Hosted, Box<rightkit_daemon::HostError>> {
    rightkit_daemon::host_with_options(
        suite,
        config(),
        handler,
        HostOptions::default().max_message(0),
    )
    .map_err(Box::new)
}
