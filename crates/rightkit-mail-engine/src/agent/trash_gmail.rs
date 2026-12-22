//! Production [`ThreadTrasher`]: the one file in `agent/` that moves mail to
//! Trash. It runs only for an [`ApprovedTrash`] value, which only
//! `approval_trash::finish_delete` can build after the user clicked Approve.
//!
//! It uses the app's own label-modify call (`gmail::modify_labels`, the call
//! the app's trash action makes): add the Trash label, remove the Inbox label.
//! That is a move to Trash, recoverable for 30 days. No permanent-delete
//! endpoint, purge or empty-Trash call is named or reachable from here. The
//! call runs on a blocking thread with no database lock held, inside one
//! deadline shorter than the engine's request deadline, and is never retried.

use super::approval::MailFailure;
use super::approval_trash::{ApprovedTrash, ThreadTrasher};
use super::mutate::BATCH;
use std::time::Duration;
use tokio::time::timeout;

const DEADLINE: Duration = Duration::from_secs(15);

pub(crate) struct GmailTrasher {
    app: crate::engine_api::StateRef,
}

impl GmailTrasher {
    pub(crate) fn new(app: crate::engine_api::StateRef) -> Self {
        GmailTrasher { app }
    }

    fn creds(&self, account: &str) -> Result<(String, String, String), MailFailure> {
        let state = self.app.app_state();
        // Check the lock again right before using credentials.
        if crate::db_gate::is_locked(state) {
            return Err(MailFailure::NoCredentials);
        }
        crate::engine_api::creds::workspace_creds_for_state(state, account)
            .map_err(|_| MailFailure::NoCredentials)
    }
}

/// Gmail message ids are short URL-safe tokens; anything else is not sent out.
fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl ThreadTrasher for GmailTrasher {
    fn trash(&self, approved: ApprovedTrash) -> Result<(), MailFailure> {
        if approved.message_ids().is_empty() || !approved.message_ids().iter().all(|i| id_ok(i)) {
            return Err(MailFailure::NoCredentials);
        }
        let (cid, secret, refresh) = self.creds(approved.account())?;
        let all = async {
            for chunk in approved.message_ids().chunks(BATCH) {
                crate::gmail::modify_labels(&cid, &secret, &refresh, chunk, &["TRASH"], &["INBOX"])
                    .await?;
            }
            Ok::<(), String>(())
        };
        crate::engine_api::run_blocking(timeout(DEADLINE, all))
            .map_err(|_| MailFailure::Gmail)?
            .map_err(|_| MailFailure::Timeout)?
            .map_err(|_| MailFailure::Gmail)
    }
}
