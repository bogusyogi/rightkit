//! Session handoff bound to the live session: restart recovery, the saga callbacks and the
//! quiescence signals.
use std::sync::Arc;

use rightkit_agent_server_log::{lock_recover, SharedStorage};
use rightkit_agent_server_supervision::daemon::handoff_saga;

use crate::events::now_iso;
use crate::live_session::LiveSession;

/// PL-008 restart recovery: drive an orphaned non-terminal handoff row (left
/// by a daemon that died mid-saga) to a terminal phase. No-op when a live
/// saga holds the intake fence, when there is no storage, or when the row is
/// absent or already terminal.
/// `fenced`: a live saga holds this session's intake fence. `live`: the session, when it is loaded.
pub async fn recover_orphaned_handoff(
    fenced: bool,
    storage: Option<&SharedStorage>,
    live: Option<Arc<LiveSession>>,
    session_id: &str,
) {
    if fenced {
        return;
    }
    let Some(storage) = storage else {
        return;
    };
    let storage = storage.clone();
    let id = session_id.to_string();
    let _ = tokio::task::spawn_blocking(move || {
        let store = storage.blocking_lock();
        let Some(row) = store.handoff_state(&id).ok().flatten() else {
            return;
        };
        if !matches!(
            row.phase.as_str(),
            "quiescing" | "source_quiesced" | "resumed"
        ) {
            return;
        }
        let callbacks = DaemonHandoffCallbacks {
            live: live.as_deref(),
            store: &store,
            epoch: row.controller_epoch,
        };
        if let handoff_saga::SagaOutcome::Refused(refusal) = handoff_saga::resume_in_progress(
            &*store,
            handoff_saga::global_intake_fence(),
            &callbacks,
            &id,
            &now_iso(),
        ) {
            tracing::warn!(session_id = %id, ?refusal, "orphaned handoff recovery refused");
        }
    })
    .await;
}

/// PL-008 saga callbacks bound to the live daemon: preflight validates the
/// target pair, drain interrupts any live turn, and stop delivers any
/// gap-arriving messages retained while intake was fenced (durable retention
/// of gap-arriving messages) before the destination is allowed to resume.
pub struct DaemonHandoffCallbacks<'a> {
    pub live: Option<&'a LiveSession>,
    pub store: &'a rightkit_agent_engine_storage::Storage,
    pub epoch: u64,
}

impl<'a> handoff_saga::HandoffCallbacks for DaemonHandoffCallbacks<'a> {
    fn preflight_target(
        &self,
        _session_id: &str,
        source: &str,
        destination: &str,
    ) -> Result<(), String> {
        if source.trim().is_empty() || destination.trim().is_empty() || source == destination {
            return Err(
                "handoff requires distinct non-empty source/destination targets".to_string(),
            );
        }
        for name in [source, destination] {
            if name != "native" && name != "claude" {
                return Err(format!(
                    "unknown handoff target '{name}': expected native or claude"
                ));
            }
        }
        if source == "claude" || destination == "claude" {
            use rightkit_agents::driver_host::vendor_cli::{detect, VendorCli};
            let status = detect(VendorCli::ClaudeCode);
            if !status.installed {
                return Err(format!(
                    "Claude Code is not installed: {}",
                    VendorCli::ClaudeCode.install_hint()
                ));
            }
            if status.signed_in == Some(false) {
                return Err(format!(
                    "Claude Code is not signed in: {}",
                    VendorCli::ClaudeCode.login_hint()
                ));
            }
        }
        Ok(())
    }

    fn drain_source(&self, _session_id: &str) -> Result<(), String> {
        if let Some(live) = self.live {
            if let Some(tx) = &live.interrupt_tx {
                let _ = tx.send(true);
            }
        }
        Ok(())
    }

    fn stop_source(&self, session_id: &str) -> Result<(), String> {
        // An unread list is not an empty one: the handoff is refused and the source keeps the session.
        let messages = self
            .store
            .pending_handoff_gap_messages(session_id, self.epoch)
            .map_err(|error| format!("read the messages held during the handoff: {error}"))?;
        let delivered_at = now_iso();
        for message in messages {
            let _ = self.store.mark_handoff_gap_delivered(
                session_id,
                self.epoch,
                &message.message_key,
                &delivered_at,
            );
        }
        Ok(())
    }
}

/// PL-008 proven-quiescence signals sourced from the live session. A
/// dormant session (no live entry) is handled at the call site — it is
/// trivially `ReadyToHandoff` since nothing is running against it.
struct SessionQuiescenceSignals<'a> {
    live: &'a LiveSession,
}

impl<'a> handoff_saga::QuiescenceSignals for SessionQuiescenceSignals<'a> {
    fn observed(&self) -> bool {
        true
    }

    fn has_pending_decision(&self) -> bool {
        !lock_recover(&self.live.pending_approvals, "handoff.pending_approvals").is_empty()
            || !lock_recover(&self.live.pending_questions, "handoff.pending_questions").is_empty()
    }

    fn has_draft(&self) -> bool {
        !lock_recover(&self.live.pending_plans, "handoff.pending_plans").is_empty()
    }

    fn has_active_work(&self) -> bool {
        for _ in 0..2 {
            if self.live.live_turn_handle.is_active()
                || self
                    .live
                    .inference_active_requests
                    .load(std::sync::atomic::Ordering::Acquire)
                    > 0
            {
                return true;
            }
            std::thread::yield_now();
        }
        false
    }
}

/// Whether the live session is proven quiet enough to hand off.
pub fn evaluate_quiescence(live: &LiveSession) -> rightkit_agent_engine_storage::QuiescenceOutcome {
    handoff_saga::evaluate_quiescence(&SessionQuiescenceSignals { live })
}
