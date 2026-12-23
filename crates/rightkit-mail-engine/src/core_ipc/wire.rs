//! The frame shape and the translation between engine types and the wire.
//!
//! Request: method = the engine method name, params = the method params. The session secret is
//! not part of the params: the host library requires it on the hello and on every request
//! (`ServiceConfig::private_secret`) and answers `unauthenticated` before any handler runs.
//! Reply: the handler's JSON, unchanged. Failure: a `ServiceError` whose code
//! says which `EngineError` it was and whose message is the exact string the
//! in-process path returns, so the frontend sees the same text in both modes.
//! Event frames (`ui.subscribe`) are the serialized `RuntimeEvent`.

use rightkit_daemon::ServiceError;
use serde_json::{json, Value};

use super::{ERR_BAD_PARAMS, ERR_FAILED, ERR_UNKNOWN_METHOD};
use crate::engine_api::EngineError;
use crate::runtime::events::RuntimeEvent;

pub(crate) fn to_service_error(e: EngineError) -> ServiceError {
    match e {
        EngineError::UnknownMethod(m) => ServiceError::new(ERR_UNKNOWN_METHOD, m),
        EngineError::BadParams { method, detail } => {
            ServiceError::new(ERR_BAD_PARAMS, detail).with_details(json!({"method": method}))
        }
        EngineError::Failed(msg) => ServiceError::new(ERR_FAILED, msg),
    }
}

/// Back to an `EngineError`. A transport failure (closed pipe, refused
/// secret, timeout) becomes `Failed` with the code in the text.
pub(crate) fn from_service_error(e: ServiceError) -> EngineError {
    match e.code.as_str() {
        ERR_FAILED => EngineError::Failed(e.message),
        ERR_UNKNOWN_METHOD => EngineError::UnknownMethod(e.message),
        ERR_BAD_PARAMS => match e.details().and_then(|d| d["method"].as_str()) {
            Some(method) => EngineError::BadParams {
                method: method.to_string(),
                detail: e.message.clone(),
            },
            None => EngineError::Failed(e.message),
        },
        code => EngineError::Failed(format!("engine {code}: {}", e.message)),
    }
}

pub(crate) fn event_to_value(event: &RuntimeEvent) -> Value {
    serde_json::to_value(event).unwrap_or(Value::Null)
}

/// `RuntimeEvent` only derives `Serialize` (`service` is a `&'static str`), so
/// the shell decodes by hand. An unknown kind yields `None`: the pump then
/// emits `ThreadsInvalidated`, the cheap snapshot that heals a missed event.
pub(crate) fn event_from_value(v: &Value) -> Option<RuntimeEvent> {
    let text = |key: &str| v.get(key).and_then(Value::as_str).map(str::to_string);
    Some(match v.get("kind")?.as_str()? {
        "sync_started" => RuntimeEvent::SyncStarted {
            account_id: text("account_id")?,
        },
        "sync_completed" => RuntimeEvent::SyncCompleted {
            account_id: text("account_id")?,
            changed: v.get("changed")?.as_u64()? as usize,
        },
        "sync_failed" => RuntimeEvent::SyncFailed {
            account_id: text("account_id")?,
            error: text("error")?,
        },
        "threads_invalidated" => RuntimeEvent::ThreadsInvalidated,
        "new_mail" => RuntimeEvent::NewMail {
            account_id: text("account_id")?,
            count: v.get("count")?.as_u64()? as usize,
            from: text("from")?,
            subject: text("subject")?,
        },
        "snooze_due" => RuntimeEvent::SnoozeDue {
            account_id: text("account_id")?,
            subject: text("subject")?,
        },
        "service_degraded" => RuntimeEvent::ServiceDegraded {
            service: static_service(&text("service")?),
            error: text("error")?,
        },
        "approval_created" => RuntimeEvent::ApprovalCreated {
            approval_id: text("approval_id")?,
        },
        "lock_changed" => RuntimeEvent::LockChanged {
            locked: v.get("locked")?.as_bool()?,
        },
        "semantic_model_install_progress" => RuntimeEvent::SemanticModelInstallProgress {
            phase: text("phase")?,
            done: v.get("done")?.as_u64()?,
            total: v.get("total")?.as_u64()?,
            file: text("file"),
        },
        _ => return None,
    })
}

/// The service names `ServiceDegraded` carries today; anything else is
/// reported under a generic name rather than leaking a string.
fn static_service(name: &str) -> &'static str {
    match name {
        "sync" => "sync",
        "outbox" => "outbox",
        "app_lock" => "app_lock",
        _ => "service",
    }
}

#[cfg(test)]
mod wire_tests;
