//! The core's side of the UI service: one `Handler` over the engine method
//! table. The session secret is required by the host library (`ServiceConfig::private_secret`)
//! on the hello and on every request, in constant time, before this handler runs; a wrong or
//! missing secret is answered `unauthenticated` and the connection closed.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_daemon::{
    host_with_options,
    stop::{StopCause, StopSource, StopToken},
    subscription::{serve_subscription, EventHub, Received},
    CallContext, Emit, Handler, HostExpectation, HostOptions, Hosted, ServiceConfig, ServiceError,
    Suite, ERROR_UNAUTHENTICATED,
};
use serde_json::{json, Value};

use super::{policy, wire, MAX_PAYLOAD_BYTES, SHUTDOWN, SUBSCRIBE};
use crate::engine_api::{approvals, EngineTransport};
use crate::runtime::events::RuntimeEvent;
use rightkit_daemon::private::PrivateSecret;

pub(crate) struct CoreHandler {
    transport: Arc<dyn EngineTransport>,
    hub: Arc<EventHub<RuntimeEvent>>,
    /// Triggered by `ui.shutdown`; the core's main thread waits on its token.
    source: StopSource,
    stop: StopToken,
    /// The shell the core expects (`core_main::shell_expectation`). Checked besides the secret
    /// (engine-split Move 10 prerequisite, gap 4).
    shell: Option<HostExpectation>,
    /// The audit token (macOS) of the last process that passed that check. It names one process
    /// instance, so the code-signature check is not repeated for every request and probe.
    admitted: Mutex<Option<[u32; 8]>>,
}

impl CoreHandler {
    pub(crate) fn new(
        transport: Arc<dyn EngineTransport>,
        hub: Arc<EventHub<RuntimeEvent>>,
        source: &StopSource,
    ) -> Self {
        Self {
            transport,
            hub,
            stop: source.token(),
            source: source.clone(),
            shell: None,
            admitted: Mutex::new(None),
        }
    }

    /// Also require that the caller runs `expect` (the shell executable): the OS-verified peer,
    /// not a claim. Fails closed: an unreadable peer is refused. The session secret stays
    /// required; this narrows who may even try it.
    pub(crate) fn with_shell_check(mut self, expect: HostExpectation) -> Self {
        self.shell = Some(expect);
        self
    }

    fn admits(&self, cx: &CallContext) -> bool {
        let Some(expect) = &self.shell else {
            return true;
        };
        let token = cx.peer().and_then(|peer| peer.audit_token);
        if token.is_some() && *self.admitted.lock().unwrap_or_else(|e| e.into_inner()) == token {
            return true;
        }
        if cx.verify_peer_executable(expect).is_err() {
            return false;
        }
        *self.admitted.lock().unwrap_or_else(|e| e.into_inner()) = token;
        true
    }

    /// The long call: the first event is the `ThreadsInvalidated` snapshot the
    /// hub queues on subscribe, then an `ApprovalCreated` for each approval
    /// still pending (one created while no subscriber was listening would
    /// otherwise be lost), then every event in order until the shell hangs up,
    /// a handoff is requested or the core is stopping.
    /// The error is boxed: `ServiceError` is large (clippy result_large_err); `call` unboxes it.
    fn subscribe(&self, cx: &CallContext, emit: &Emit) -> Result<Value, Box<ServiceError>> {
        let rx = self.hub.subscribe();
        serve_subscription(
            cx,
            emit,
            &self.stop,
            rx,
            || pending_approval_events(&*self.transport),
            |item| match item {
                Received::Event(event) => Some(wire::event_to_value(&event)),
                // An unbounded hub loses nothing.
                Received::Lagged { .. } => None,
            },
        )
        .map_err(Box::new)
    }
}

/// One `ApprovalCreated` per approval that is pending right now. A locked or
/// failing engine yields none (the shell reads the queue itself once unlocked).
fn pending_approval_events(transport: &dyn EngineTransport) -> Vec<RuntimeEvent> {
    let list = match transport.call(approvals::PENDING, json!({})) {
        Ok(list) => list,
        Err(e) => {
            eprintln!("pending approvals not re-sent: {e}");
            return Vec::new();
        }
    };
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .map(|id| RuntimeEvent::ApprovalCreated {
            approval_id: id.to_string(),
        })
        .collect()
}

fn unauthenticated() -> ServiceError {
    ServiceError::new(ERROR_UNAUTHENTICATED, "peer is not the shell executable")
}

impl Handler for CoreHandler {
    fn call(
        &self,
        cx: &CallContext,
        method: &str,
        params: &Value,
        emit: &Emit,
    ) -> Result<Value, ServiceError> {
        // The session secret was already checked by the host library for this request, for every
        // method including the lock and key ones: a process that never received it from the
        // shell's stdin cannot reach this handler.
        if !self.admits(cx) {
            return Err(unauthenticated());
        }
        match method {
            SUBSCRIBE => self.subscribe(cx, emit).map_err(|e| *e),
            SHUTDOWN => {
                self.source.trigger(StopCause::Requested);
                Ok(json!({"ok": true}))
            }
            other => self
                .transport
                .call(other, params.clone())
                .map_err(wire::to_service_error),
        }
    }
}

/// Host the UI service on the launch's private suite.
pub(crate) fn start(
    suite: &Suite,
    handler: CoreHandler,
    secret: PrivateSecret,
) -> Result<Hosted, String> {
    let host = crate::host::host();
    let mut cfg = ServiceConfig::new(
        host.services.ui_service,
        host.services.core_label,
        50,
        host.identity.app_version,
        policy::allowlist(),
    )
    .private_secret(secret);
    cfg.takeover_timeout = Duration::from_secs(5);
    let options = HostOptions::default().max_message(MAX_PAYLOAD_BYTES);
    host_with_options(suite, cfg, Arc::new(handler), options).map_err(|e| e.to_string())
}

#[cfg(test)]
mod host_tests;
