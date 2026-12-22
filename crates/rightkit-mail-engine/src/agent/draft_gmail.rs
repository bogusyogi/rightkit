//! Production [`DraftCreator`]: creates a draft in the user's Gmail Drafts with
//! the app's own tokens (the same `drafts` and `labels` modules the compose
//! window uses). It runs on the transport's per-connection thread, with no
//! database lock held, and is bounded by fixed deadlines that sum to less than
//! the engine's 20 second request deadline. It never reaches a mail-sending
//! endpoint: it only creates a draft and, when the option is on, labels it.

use super::attachment::AttachmentRequest;
use super::draft::{DraftCreated, DraftCreator, DraftFailure, DraftRequest, LABEL_NAME};
use super::forward::{safe_filename, safe_mime, ForwardCreated, ForwardRequest};
use super::mutate::{ModifyFailure, ModifyRequest};
use crate::gmail::OutgoingAttachment;
use crate::google::Google;
use std::time::Duration;
use tokio::time::timeout;

const DRAFT_DEADLINE: Duration = Duration::from_secs(10);
const LABEL_DEADLINE: Duration = Duration::from_secs(5);

pub(crate) struct GmailDrafts {
    app: crate::engine_api::StateRef,
}

impl GmailDrafts {
    pub(crate) fn new(app: crate::engine_api::StateRef) -> Self {
        GmailDrafts { app }
    }
}

impl GmailDrafts {
    /// The account's credentials, checking the lock again right before use.
    fn creds(&self, account: &str) -> Result<(String, String, String), DraftFailure> {
        let state = self.app.app_state();
        if crate::db_gate::is_locked(state) {
            return Err(DraftFailure::NoCredentials);
        }
        crate::engine_api::creds::workspace_creds_for_state(state, account)
            .map_err(|_| DraftFailure::NoCredentials)
    }
}

impl DraftCreator for GmailDrafts {
    fn create(&self, req: &DraftRequest, label: bool) -> Result<DraftCreated, DraftFailure> {
        // The gate checked the lock; `creds` checks again right before use.
        let creds = self.creds(&req.account)?;
        crate::engine_api::run_blocking(run(creds, req, label)).map_err(|_| DraftFailure::Gmail)?
    }

    fn modify(&self, req: &ModifyRequest) -> Result<(), ModifyFailure> {
        let creds = self.creds(&req.account).map_err(|why| ModifyFailure {
            why,
            applied_chunks: 0,
        })?;
        crate::engine_api::run_blocking(super::mutate_gmail::run(creds, req)).map_err(|_| {
            ModifyFailure {
                why: DraftFailure::Gmail,
                applied_chunks: 0,
            }
        })?
    }

    fn forward(&self, req: &ForwardRequest) -> Result<ForwardCreated, DraftFailure> {
        let creds = self.creds(&req.account)?;
        crate::engine_api::run_blocking(super::forward_gmail::run(creds, req))
            .map_err(|_| DraftFailure::Gmail)?
    }

    fn fetch_attachment(&self, req: &AttachmentRequest) -> Result<Vec<u8>, DraftFailure> {
        let creds = self.creds(&req.account)?;
        crate::engine_api::run_blocking(super::attachment_gmail::run(creds, req))
            .map_err(|_| DraftFailure::Gmail)?
    }

    fn export_root(&self) -> Option<std::path::PathBuf> {
        Some(super::export::default_root())
    }
}

async fn run(
    (cid, secret, refresh): (String, String, String),
    req: &DraftRequest,
    label: bool,
) -> Result<DraftCreated, DraftFailure> {
    // The files were read by the gate; the name and type are app-chosen and
    // still pass through the header-safe helpers forward uses.
    let files: Vec<OutgoingAttachment> = req
        .attachments
        .iter()
        .map(|a| OutgoingAttachment {
            filename: safe_filename(&a.name),
            mime_type: safe_mime(a.mime),
            data_b64: rightkit_crypto::base64_encode(&a.data),
        })
        .collect();
    let raw = crate::gmail::build_raw_mime(
        &req.account,
        &req.to.join(", "),
        &req.cc.join(", "),
        &req.bcc.join(", "),
        &req.subject,
        &req.body,
        false,
        req.in_reply_to.as_deref(),
        &files,
    );
    let (draft_id, message_id) = timeout(
        DRAFT_DEADLINE,
        crate::drafts::create_draft(&cid, &secret, &refresh, &raw, req.reply_thread.as_deref()),
    )
    .await
    .map_err(|_| DraftFailure::Timeout)?
    .map_err(|_| DraftFailure::Gmail)?;
    // The draft stands whatever happens to the label.
    let labelled = match (label, message_id) {
        (true, Some(mid)) => timeout(LABEL_DEADLINE, apply_label(&cid, &secret, &refresh, mid))
            .await
            .is_ok_and(|r| r.is_ok()),
        _ => false,
    };
    Ok(DraftCreated { draft_id, labelled })
}

/// Find the "Agent draft" label (create it when missing) and put it on the
/// draft's message.
async fn apply_label(
    cid: &str,
    secret: &str,
    refresh: &str,
    message_id: String,
) -> Result<(), String> {
    let g = Google::new(cid.to_string(), secret.to_string(), refresh.to_string());
    let existing = crate::gmail::list_labels(&g).await.map_err(String::from)?;
    let id = match existing.into_iter().find(|l| l.name == LABEL_NAME) {
        Some(l) => l.id,
        None => {
            crate::labels::create_label(cid, secret, refresh, LABEL_NAME)
                .await?
                .id
        }
    };
    crate::gmail::modify_labels(cid, secret, refresh, &[message_id], &[id.as_str()], &[]).await
}
