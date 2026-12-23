//! The agent service as the core hosts it (engine-split Move 7). The agent service runs in the
//! process that owns the database, so the gate, the pairing registry, the audit log and the
//! approval store are one process away from the SQLCipher key and nowhere else.
//!
//! What this file does not do: decide an approval. An agent's `send`, `forward` and `delete` only
//! create a pending approval (`agent::gate`); this host then publishes `ApprovalCreated { id }` on
//! the event hub, the shell's `ui.subscribe` pump carries it to the window, and the user's click
//! comes back as `approvals.approve` on the UI service, which needs the session secret. The agent
//! service has its own allowlist and no approval method, and it never sees the secret.

use std::sync::Arc;

use rightkit_daemon::Hosted;

use crate::agent::draft::DraftCreator;
use crate::agent::draft_gmail::GmailDrafts;
use crate::agent::service::{host_with, AccessProvider};
use crate::engine_api::StateRef;
use crate::runtime::events::{EventSink, RuntimeEvent};
use crate::AppState;

/// The core's [`AccessProvider`]: the database state it owns, the Gmail draft path over the same
/// state, and the hub the approval event goes to.
pub(crate) struct CoreAgentAccess {
    state: StateRef,
    drafts: GmailDrafts,
    sink: Arc<dyn EventSink>,
}

impl CoreAgentAccess {
    pub(crate) fn new(state: StateRef, sink: Arc<dyn EventSink>) -> Self {
        Self {
            drafts: GmailDrafts::new(state.clone()),
            state,
            sink,
        }
    }
}

impl AccessProvider for CoreAgentAccess {
    type Access = AppState;

    fn with_access<R>(&self, f: impl FnOnce(&AppState) -> R) -> R {
        f(self.state.app_state())
    }

    fn drafts(&self) -> &dyn DraftCreator {
        &self.drafts
    }

    /// The id only, never content: the card fetches its own content by id.
    fn approval_created(&self, approval_id: &str) {
        self.sink.emit(RuntimeEvent::ApprovalCreated {
            approval_id: approval_id.to_string(),
        });
    }
}

/// Host the agent service in the per-user suite (the suite the command-line client uses).
/// The caller keeps the handle for the life of the core.
pub(crate) fn start(state: StateRef, sink: Arc<dyn EventSink>) -> Result<Hosted, String> {
    host_with(CoreAgentAccess::new(state, sink))
}

#[cfg(test)]
mod agent_host_tests;
