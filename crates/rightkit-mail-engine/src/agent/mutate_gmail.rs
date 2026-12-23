//! Production side of `label`, `archive` and `move`: one Gmail batch change
//! per 1000 messages, through the app's existing label-modify call
//! (`gmail::modify_labels`, the one the app's own archive and relabel use).
//! It runs on the transport's per-connection thread with no database lock
//! held, inside one deadline shorter than the engine's 20 second request
//! deadline. The label sets were validated by `mutate`; this file reaches no
//! trash, spam or delete endpoint.

use super::draft::DraftFailure;
use super::mutate::{ModifyFailure, ModifyRequest, BATCH};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::time::timeout;

const MODIFY_DEADLINE: Duration = Duration::from_secs(15);

/// A failure carries the count of whole batches Gmail took before it, so the
/// audit row can say the change may be partly applied.
pub(super) async fn run(
    (cid, secret, refresh): (String, String, String),
    req: &ModifyRequest,
) -> Result<(), ModifyFailure> {
    let add: Vec<&str> = req.add.iter().map(String::as_str).collect();
    let remove: Vec<&str> = req.remove.iter().map(String::as_str).collect();
    let done = AtomicUsize::new(0);
    let all = async {
        for chunk in req.message_ids.chunks(BATCH) {
            crate::gmail::modify_labels(&cid, &secret, &refresh, chunk, &add, &remove).await?;
            done.fetch_add(1, Ordering::SeqCst);
        }
        Ok::<(), String>(())
    };
    let outcome = timeout(MODIFY_DEADLINE, all).await;
    let fail = |why| ModifyFailure {
        why,
        applied_chunks: done.load(Ordering::SeqCst),
    };
    match outcome {
        Err(_) => Err(fail(DraftFailure::Timeout)),
        Ok(Err(_)) => Err(fail(DraftFailure::Gmail)),
        Ok(Ok(())) => Ok(()),
    }
}
