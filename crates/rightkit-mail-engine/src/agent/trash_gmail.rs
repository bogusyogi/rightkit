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
use super::gmail_accounts::GmailAccounts;
use super::mutate::BATCH;
use crate::google::Google;
use std::time::Duration;
use tokio::time::timeout;

const DEADLINE: Duration = Duration::from_secs(15);

pub(crate) struct GmailTrasher {
    pub(super) accounts: GmailAccounts,
}

impl GmailTrasher {
    pub(crate) fn new(app: crate::engine_api::StateRef) -> Self {
        GmailTrasher {
            accounts: GmailAccounts::new(app),
        }
    }

    fn client(&self, account: &str) -> Result<Google, MailFailure> {
        self.accounts
            .client(account)
            .ok_or(MailFailure::NoCredentials)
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

/// Move the messages to Trash: label changes only.
pub(super) async fn move_to_trash(g: &Google, message_ids: &[String]) -> Result<(), MailFailure> {
    let all = async {
        for chunk in message_ids.chunks(BATCH) {
            crate::gmail::modify_labels_with(g, chunk, &["TRASH"], &["INBOX"]).await?;
        }
        Ok::<(), String>(())
    };
    timeout(DEADLINE, all)
        .await
        .map_err(|_| MailFailure::Timeout)?
        .map_err(|_| MailFailure::Gmail)
}

impl ThreadTrasher for GmailTrasher {
    fn trash(&self, approved: ApprovedTrash) -> Result<(), MailFailure> {
        if approved.message_ids().is_empty() || !approved.message_ids().iter().all(|i| id_ok(i)) {
            return Err(MailFailure::NoCredentials);
        }
        let g = self.client(approved.account())?;
        crate::engine_api::run_blocking(move_to_trash(&g, approved.message_ids()))
            .map_err(|_| MailFailure::Gmail)?
    }
}
