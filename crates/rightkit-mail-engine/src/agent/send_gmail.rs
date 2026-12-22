//! Production [`DraftMailer`]: the only file in `agent/` that names a send
//! path. It reads a draft back from Gmail for the approval card and, given an
//! [`Approved`] value, sends that draft. `deliver` is reachable only through
//! `approval::approve` (the sole code that can build an `Approved`), which the
//! app's own webview calls from the Approve button. Both calls run on a
//! blocking thread with no database lock held and carry a fixed deadline.

use super::approval::{Approved, DraftMailer, MailFailure};
use super::draft_view::{parse_gmail_draft, FetchedDraft};
use std::time::Duration;
use tokio::time::timeout;

const FETCH_DEADLINE: Duration = Duration::from_secs(10);
const DELIVER_DEADLINE: Duration = Duration::from_secs(20);

pub(crate) struct GmailMailer {
    app: crate::engine_api::StateRef,
}

impl GmailMailer {
    pub(crate) fn new(app: crate::engine_api::StateRef) -> Self {
        GmailMailer { app }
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

/// Gmail draft ids are short URL-safe tokens; anything else is not sent to a URL.
fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl DraftMailer for GmailMailer {
    fn fetch(&self, account: &str, draft_id: &str) -> Result<FetchedDraft, MailFailure> {
        if !id_ok(draft_id) {
            return Err(MailFailure::Gmail);
        }
        let (cid, secret, refresh) = self.creds(account)?;
        let json = crate::engine_api::run_blocking(timeout(
            FETCH_DEADLINE,
            crate::drafts::get_draft(&cid, &secret, &refresh, draft_id),
        ))
        .map_err(|_| MailFailure::Gmail)?
        .map_err(|_| MailFailure::Timeout)?
        .map_err(|_| MailFailure::Gmail)?;
        parse_gmail_draft(&json)
            .map(|(_, d)| d)
            .ok_or(MailFailure::Gmail)
    }

    fn deliver(&self, approved: Approved) -> Result<String, MailFailure> {
        if !id_ok(approved.draft_id()) {
            return Err(MailFailure::Gmail);
        }
        let (cid, secret, refresh) = self.creds(approved.account())?;
        crate::engine_api::run_blocking(timeout(
            DELIVER_DEADLINE,
            crate::drafts::send_existing_draft(&cid, &secret, &refresh, approved.draft_id()),
        ))
        .map_err(|_| MailFailure::Gmail)?
        .map_err(|_| MailFailure::Timeout)?
        .map_err(|_| MailFailure::Gmail)
    }
}
