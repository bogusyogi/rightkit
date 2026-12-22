//! Pure mapping from a `RuntimeEvent` to the window event the frontend hears
//! (engine-split Move 3). No window-toolkit types: the shell bridge calls it, and tests
//! check every variant without an app. Event names are a frontend contract, supplied by the host.

use serde_json::{json, Value};

use super::events::RuntimeEvent;
use crate::host::host;

/// Mail arrived or a snooze ended (`count` 0); `@rightkit/mail-ui` listens under this name.
const MAIL_ARRIVED: &str = "mail-new";

/// The window event name for a runtime event. Exhaustive on purpose: a new
/// variant fails to compile until it is mapped.
pub fn wire_name(event: &RuntimeEvent) -> &'static str {
    let names = &host().events;
    match event {
        RuntimeEvent::SyncStarted { .. } => names.sync_started,
        RuntimeEvent::SyncCompleted { .. } => names.sync_complete,
        RuntimeEvent::SyncFailed { .. } => names.sync_failed,
        RuntimeEvent::ThreadsInvalidated => names.threads_invalidated,
        RuntimeEvent::NewMail { .. } | RuntimeEvent::SnoozeDue { .. } => MAIL_ARRIVED,
        RuntimeEvent::ServiceDegraded { .. } => names.service_degraded,
        RuntimeEvent::ApprovalCreated { .. } => names.approval_pending,
        RuntimeEvent::LockChanged { .. } => names.lock_changed,
        RuntimeEvent::SemanticModelInstallProgress { .. } => names.model_install_progress,
    }
}

/// The window event name and its payload. The window toolkit serializes the payload itself,
/// so objects are passed as objects: a pre-serialized string reaches the window
/// as a string, and listeners that read its fields ignore the event.
pub fn wire_message(event: &RuntimeEvent) -> (&'static str, Value) {
    let name = wire_name(event);
    let payload = match event {
        RuntimeEvent::SyncStarted { account_id } => json!({ "account_id": account_id }),
        RuntimeEvent::SyncCompleted {
            account_id,
            changed,
        } => json!({ "account_id": account_id, "changed": changed, "ok": true }),
        RuntimeEvent::SyncFailed { account_id, error } => {
            json!({ "account_id": account_id, "error": error })
        }
        RuntimeEvent::ThreadsInvalidated => json!({}),
        // Ids and counts only: sender and subject stay in the shell.
        RuntimeEvent::NewMail {
            account_id, count, ..
        } => json!({ "account_id": account_id, "count": count }),
        RuntimeEvent::SnoozeDue { account_id, .. } => {
            json!({ "account_id": account_id, "count": 0 })
        }
        // The serialized event itself (`kind`, `service`, `error`).
        RuntimeEvent::ServiceDegraded { .. } => {
            serde_json::to_value(event).unwrap_or_else(|_| json!({}))
        }
        // The window listens for the bare id.
        RuntimeEvent::ApprovalCreated { approval_id } => Value::String(approval_id.clone()),
        RuntimeEvent::LockChanged { locked } => json!({ "locked": locked }),
        // The `InstallProgress` object the Settings panel reads.
        RuntimeEvent::SemanticModelInstallProgress {
            phase,
            done,
            total,
            file,
        } => json!({ "phase": phase, "done": done, "total": total, "file": file }),
    };
    (name, payload)
}
