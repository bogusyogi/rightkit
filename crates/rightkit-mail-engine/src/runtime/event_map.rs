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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::install_host;

    /// One event per window name.
    fn one_per_name() -> Vec<RuntimeEvent> {
        vec![
            RuntimeEvent::SyncStarted {
                account_id: "a".into(),
            },
            RuntimeEvent::SyncCompleted {
                account_id: "a".into(),
                changed: 1,
            },
            RuntimeEvent::SyncFailed {
                account_id: "a".into(),
                error: "e".into(),
            },
            RuntimeEvent::ThreadsInvalidated,
            RuntimeEvent::SnoozeDue {
                account_id: "a".into(),
                subject: "s".into(),
            },
            RuntimeEvent::ServiceDegraded {
                service: "sync",
                error: "e".into(),
            },
            RuntimeEvent::ApprovalCreated {
                approval_id: "ap1".into(),
            },
            RuntimeEvent::LockChanged { locked: true },
            RuntimeEvent::SemanticModelInstallProgress {
                phase: "download".into(),
                done: 5,
                total: 9,
                file: Some("m.onnx".into()),
            },
        ]
    }

    #[test]
    fn every_kind_of_event_has_a_distinct_wire_name() {
        install_host();
        let mut seen = std::collections::HashSet::new();
        for e in one_per_name() {
            assert!(seen.insert(wire_name(&e)), "duplicate name for {e:?}");
        }
    }

    #[test]
    fn approval_created_reaches_the_window_as_the_bare_id() {
        install_host();
        let (name, payload) = wire_message(&RuntimeEvent::ApprovalCreated {
            approval_id: "ap1".into(),
        });
        assert_eq!(name, host().events.approval_pending);
        assert_eq!(payload, Value::String("ap1".into()));
    }

    #[test]
    fn progress_and_lock_payloads_keep_their_fields() {
        install_host();
        let (_, p) = wire_message(&RuntimeEvent::SemanticModelInstallProgress {
            phase: "done".into(),
            done: 2,
            total: 2,
            file: None,
        });
        assert_eq!(p, json!({"phase":"done","done":2,"total":2,"file":null}));
        let (_, l) = wire_message(&RuntimeEvent::LockChanged { locked: false });
        assert_eq!(l, json!({"locked": false}));
    }
}
