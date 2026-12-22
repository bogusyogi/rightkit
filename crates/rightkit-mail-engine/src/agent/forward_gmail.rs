//! Production side of `forward`: builds the forward draft in the user's Gmail
//! Drafts with the app's own tokens. The original message's attachments are
//! fetched through the app's attachment path (`attachment_gmail`), the MIME is
//! built by the same `gmail::build_raw_mime` the compose window uses, and the
//! new draft is created with `drafts::create_draft` and read back once so the
//! approval card can later tell whether it was edited. It reaches no
//! mail-sending endpoint: it only creates a draft. Runs on the transport's
//! per-connection thread with no database lock held; the three deadlines sum
//! to 14 seconds, so the request stays under the engine's 20 second deadline.
//! No process-wide lock is held while it runs.
//!
//! A draft created here stays in Gmail Drafts if the read-back fails; the agent
//! then gets `draft_failed` and no approval exists.

use super::attachment::AttachmentRequest;
use super::draft::DraftFailure;
use super::draft_view::parse_gmail_draft;
use super::forward::{
    attachments_digest, safe_filename, safe_mime, ForwardCreated, ForwardRequest,
    ATTACHMENT_TOTAL_MAX,
};
use crate::gmail::OutgoingAttachment;
use futures::stream::{Stream, StreamExt};
use rightkit_fs::digest::Sha256Hasher;
use std::future::Future;
use std::time::Duration;
use tokio::time::timeout;

const ATTACHMENT_DEADLINE: Duration = Duration::from_secs(6);
const DRAFT_DEADLINE: Duration = Duration::from_secs(5);
const READBACK_DEADLINE: Duration = Duration::from_secs(3);
/// Attachment downloads in flight at once; they share `ATTACHMENT_DEADLINE`.
const FETCH_CONCURRENCY: usize = 6;

type Creds = (String, String, String);

/// The attachments encoded for the new message, with their combined digest
/// and total size.
struct Gathered {
    files: Vec<OutgoingAttachment>,
    digest: String,
    bytes: i64,
}

/// Runs the fetches `FETCH_CONCURRENCY` at a time and yields results in list order.
fn in_order<F: Future>(fetches: Vec<F>) -> impl Stream<Item = F::Output> {
    futures::stream::iter(fetches).buffered(FETCH_CONCURRENCY)
}

/// The original attachments, encoded for the new message. Stops at the total
/// size cap (the sizes in the local table were checked, the bytes are too).
/// The MIME type and file name are made safe for the headers they land in, and
/// one digest over the bytes is taken from what was already fetched.
async fn gather(creds: &Creds, list: &[AttachmentRequest]) -> Result<Gathered, DraftFailure> {
    let mut files = Vec::with_capacity(list.len());
    let mut sums: Vec<[u8; 32]> = Vec::with_capacity(list.len());
    let mut total: i64 = 0;
    let fetches: Vec<_> = list
        .iter()
        .map(|a| super::attachment_gmail::run(creds.clone(), a))
        .collect();
    let mut fetched = std::pin::pin!(in_order(fetches));
    for a in list {
        let Some(bytes) = fetched.next().await else {
            break;
        };
        let bytes = bytes?;
        total += bytes.len() as i64;
        if total > ATTACHMENT_TOTAL_MAX {
            return Err(DraftFailure::Gmail);
        }
        let mut hasher = Sha256Hasher::new();
        hasher.update(&bytes);
        sums.push(hasher.finalize_bytes());
        files.push(OutgoingAttachment {
            filename: safe_filename(&a.name),
            mime_type: safe_mime(&a.mime),
            data_b64: rightkit_crypto::base64_encode(&bytes),
        });
    }
    Ok(Gathered {
        files,
        digest: attachments_digest(&sums),
        bytes: total,
    })
}

pub(super) async fn run(
    creds: Creds,
    req: &ForwardRequest,
) -> Result<ForwardCreated, DraftFailure> {
    let (cid, secret, refresh) = &creds;
    let gathered = timeout(ATTACHMENT_DEADLINE, gather(&creds, &req.attachments))
        .await
        .map_err(|_| DraftFailure::Timeout)??;
    let raw = crate::gmail::build_raw_mime(
        &req.account,
        &req.to.join(", "),
        &req.cc.join(", "),
        &req.bcc.join(", "),
        &req.subject,
        &req.body,
        false,
        None,
        &gathered.files,
    );
    let (draft_id, _message_id) = timeout(
        DRAFT_DEADLINE,
        crate::drafts::create_draft(cid, secret, refresh, &raw, None),
    )
    .await
    .map_err(|_| DraftFailure::Timeout)?
    .map_err(|_| DraftFailure::Gmail)?;
    if draft_id.is_empty() {
        return Err(DraftFailure::Gmail);
    }
    // Read the new draft back: its content hash is what the card compares.
    let json = timeout(
        READBACK_DEADLINE,
        crate::drafts::get_draft(cid, secret, refresh, &draft_id),
    )
    .await
    .map_err(|_| DraftFailure::Timeout)?
    .map_err(|_| DraftFailure::Gmail)?;
    let (_, fetched) = parse_gmail_draft(&json).ok_or(DraftFailure::Gmail)?;
    Ok(ForwardCreated {
        draft_id,
        hash: fetched.hash(),
        attachment_digest: gathered.digest,
        attachment_bytes: gathered.bytes,
    })
}
