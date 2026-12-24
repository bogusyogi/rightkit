//! What a host transcribing whole files needs beside [`crate::TranscribeOptions`].

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use crate::CancelToken;

/// A token over the host's own cancel flag: setting the flag cancels the request.
impl From<Arc<AtomicBool>> for CancelToken {
    fn from(flag: Arc<AtomicBool>) -> Self {
        Self(flag)
    }
}

/// The stall timeout for one whole file of length `audio`. A queue host reports `Queued` and
/// `Running` and is gone only when its record goes, so no limit applies there. A pre-queue host
/// sends nothing until the result and pauses batch work while the user dictates, so the limit
/// covers the whole job and a dictation pause.
pub fn batch_stall_timeout(audio: Duration) -> Duration {
    Duration::from_secs(600).saturating_add(audio.saturating_mul(2))
}
