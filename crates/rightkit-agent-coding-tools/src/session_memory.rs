//! What this crate keeps in process-wide maps for one session, and when it goes.
//!
//! | Map | Left memory ([`release_session`]) | Deleted ([`forget_session`]) |
//! | --- | --- | --- |
//! | effect receipts (`effect_receipt_store`) | the copy in memory, when a durable store has them | all |
//! | file tracking (`shell::change_diff`) | the last manifest, the turn state | also the trackers and changed names |
//! | sub-agent results (`spawn_subagent`) | those past their retention | also the finished ones |
//! | handoff (`handoff`) | a completed one | any |
//! | cloud runs, target credentials | kept: a resume needs them | all |
//! | refreshed credentials, inbox, tunnels | the engine's `retire_session_compaction_state` | the same |
//!
//! Read receipts and seen lines belong to the session's `FileService` and background shells to its
//! store, both dropped with its `ToolContext`.

/// Call when a session leaves memory for any reason, once its engine has ended. Loses nothing a
/// later resume needs.
pub fn release_session(session_id: &str) {
    crate::effect_receipt_store::release_session_ledger(session_id);
    crate::handoff::HandoffController::clear_completed(session_id);
    crate::spawn_subagent::release_background_results(session_id, false);
    #[cfg(feature = "host")]
    crate::shell::release_file_tracking(session_id, false);
}

/// Call when a session is deleted for good, instead of [`release_session`]. Deletes its stored effect
/// receipts too.
pub async fn forget_session(session_id: &str) {
    crate::effect_receipt_store::retire_session_effects(session_id).await;
    crate::handoff::HandoffController::clear(session_id);
    crate::spawn_subagent::release_background_results(session_id, true);
    crate::cloud_workspace::retire_runs(session_id);
    crate::cloud_endpoint::retire_target_credentials(session_id);
    #[cfg(feature = "host")]
    crate::shell::release_file_tracking(session_id, true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_released_session_keeps_receipts_that_exist_nowhere_else() {
        let session = "session-memory-test";
        let receipt = crate::effect_receipt_store::begin_effect(session, vec!["/w/a".into()], "x")
            .await
            .unwrap();
        release_session(session);
        let left = crate::effect_receipt_store::unknown_outcomes(session).await;
        assert_eq!(left.len(), 1, "no durable store in this test");
        assert_eq!(left[0].id, receipt);
        forget_session(session).await;
        assert!(crate::effect_receipt_store::unknown_outcomes(session)
            .await
            .is_empty());
    }
}
