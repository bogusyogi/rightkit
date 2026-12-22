//! Production side of `attachment`: the bytes of one attachment through the
//! app's own attachment path (the disk cache first, then the Gmail attachment
//! download the reader and the Downloads command use). Runs with no database
//! lock held and inside one 12 second deadline; the scan that follows shares
//! the 18 second total in `attachment::TOTAL_BUDGET`, under the engine's 20
//! second request deadline. Writing the file is `export`'s job, not this file's.

use super::attachment::AttachmentRequest;
use super::draft::DraftFailure;
use std::time::Duration;
use tokio::time::timeout;

const FETCH_DEADLINE: Duration = Duration::from_secs(12);

pub(super) async fn run(
    (cid, secret, refresh): (String, String, String),
    req: &AttachmentRequest,
) -> Result<Vec<u8>, DraftFailure> {
    let fetch = crate::attach_cache::get_or_fetch(
        &req.account,
        &req.message_id,
        &req.attachment_id,
        || {
            crate::attachments::download_attachment(
                &cid,
                &secret,
                &refresh,
                &req.message_id,
                &req.attachment_id,
            )
        },
    );
    timeout(FETCH_DEADLINE, fetch)
        .await
        .map_err(|_| DraftFailure::Timeout)?
        .map_err(|_| DraftFailure::Gmail)
}
