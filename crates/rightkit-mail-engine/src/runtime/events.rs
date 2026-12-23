// Runtime event bus. Services publish `RuntimeEvent` values; the shell-side
// bridge turns each one, as it arrives, into its window event (`event_map`).
// No service ever calls `app.emit` directly.
//
use rightkit_daemon::subscription::{EventHub, Overflow};
use serde::Serialize;

/// A typed runtime event. Shell events that are NOT runtime state
/// (e.g. "tray-compose", "mailto-open", "menu-settings") stay as raw window
/// events emitted by the shell — they describe user intent at the shell layer, not
/// runtime state transitions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuntimeEvent {
    /// Sync started pulling for an account.
    SyncStarted { account_id: String },
    /// Sync completed. `changed` is the number of messages applied to the
    /// local mirror (0 means no-op).
    SyncCompleted { account_id: String, changed: usize },
    /// Sync apply or fetch failed for an account.
    SyncFailed { account_id: String, error: String },
    /// Local mirror changed such that all thread-list views must re-query.
    /// Issued by SyncService after a successful apply that mutated `threads`
    /// / `messages` / labels.
    ThreadsInvalidated,
    /// New unread inbox mail, once per message; `from` and `subject` are the newest one's. They
    /// reach the shell for its notification and are never forwarded to the window.
    NewMail {
        account_id: String,
        count: usize,
        from: String,
        subject: String,
    },
    /// A snooze ended. `subject` as for `NewMail`.
    SnoozeDue { account_id: String, subject: String },
    /// A service degraded but did not stop. `service` is the static service
    /// name (`"sync"`, `"outbox"`, …).
    ServiceDegraded {
        service: &'static str,
        error: String,
    },
    /// An agent asked to send, forward or delete: the window must show an
    /// approval card. Carries the approval id only, never content.
    ApprovalCreated { approval_id: String },
    /// The app lock changed state. `locked` is true while the database is
    /// closed behind the lock.
    LockChanged { locked: bool },
    /// Progress of `install_semantic_model` (phase, bytes, current file).
    SemanticModelInstallProgress {
        phase: String,
        done: u64,
        total: u64,
        file: Option<String>,
    },
}

/// Sink for runtime events. Implementations must be cheap to call and
/// non-blocking.
pub trait EventSink: Send + Sync {
    fn emit(&self, event: RuntimeEvent);
}

/// The runtime event hub: the RightKit hub, unbounded (events are small and rare), whose
/// first event for every subscriber is the `ThreadsInvalidated` snapshot. The snapshot takes no
/// lock, so a publisher may hold any.
pub fn event_hub() -> EventHub<RuntimeEvent> {
    EventHub::new(Overflow::Unbounded).with_snapshot(|| RuntimeEvent::ThreadsInvalidated)
}

impl EventSink for EventHub<RuntimeEvent> {
    fn emit(&self, event: RuntimeEvent) {
        self.publish(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_daemon::subscription::Received;

    #[test]
    fn a_subscriber_gets_a_snapshot_then_events_in_order() {
        let hub = event_hub();
        let rx = hub.subscribe();
        let sent = [
            RuntimeEvent::ApprovalCreated {
                approval_id: "x".into(),
            },
            RuntimeEvent::LockChanged { locked: true },
        ];
        for event in sent.clone() {
            hub.emit(event);
        }
        let mut got = Vec::new();
        while let Ok(Received::Event(event)) = rx.try_recv() {
            got.push(event);
        }
        let mut expected = vec![RuntimeEvent::ThreadsInvalidated];
        expected.extend(sent);
        assert_eq!(got, expected);
    }

    #[test]
    fn a_runtime_event_serializes_with_its_kind_tag_and_fields() {
        let e = RuntimeEvent::ServiceDegraded {
            service: "sync",
            error: "rate limited".into(),
        };
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.contains("\"kind\":\"service_degraded\""), "{s}");
        assert!(s.contains("\"service\":\"sync\""), "{s}");
        assert!(s.contains("\"error\":\"rate limited\""), "{s}");
    }
}
