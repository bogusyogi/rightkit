//! What Gmail's rate limiting did to one sync pass, as numbers only: no ids, URLs, addresses or
//! content. The tally is task-local, so passes running at the same time never share it, and
//! nothing is counted outside [`collect`].

use rightkit_http::{parse_retry_after, AttemptOutcome};
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// The rate-limit and concurrency figures of one sync pass.
#[derive(Debug, Clone, Copy, Default)]
pub struct SyncStats {
    /// HTTP 429 replies received, including the ones a retry then recovered from.
    pub rate_limit_replies: u32,
    /// The longest Retry-After any of those replies asked for; zero when none sent one.
    pub longest_retry_after: Duration,
    /// The longest single wait chosen before retrying a rate-limited request.
    pub longest_wait: Duration,
    /// All such waits added up. Parallel fetches wait side by side, so this can exceed the pass
    /// time. A batch retry also covers Gmail's 403 form of a rate limit, which is not a 429.
    pub total_wait: Duration,
    /// The most message fetches in flight at one moment.
    pub peak_parallel_fetches: usize,
}

tokio::task_local! {
    static TALLY: Arc<Mutex<SyncStats>>;
}

fn update(change: impl FnOnce(&mut SyncStats)) {
    // An error means no pass is collecting on this task, so there is nothing to count.
    let _ = TALLY.try_with(|tally| {
        change(&mut tally.lock().unwrap_or_else(PoisonError::into_inner));
    });
}

pub(crate) fn note_wait(wait: Duration) {
    update(|stats| {
        stats.longest_wait = stats.longest_wait.max(wait);
        stats.total_wait = stats.total_wait.saturating_add(wait);
    });
}

pub(crate) fn note_in_flight(count: usize) {
    update(|stats| stats.peak_parallel_fetches = stats.peak_parallel_fetches.max(count));
}

/// Observer for the shared HTTP client. It sees every attempt, so it also counts the 429s the
/// client retries by itself, which never reach the batch backoff.
pub(crate) fn observe_attempt(outcome: &AttemptOutcome) {
    if outcome.status != Some(429) {
        return;
    }
    let advised = outcome
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
        .and_then(|(_, value)| parse_retry_after(value));
    update(|stats| {
        stats.rate_limit_replies = stats.rate_limit_replies.saturating_add(1);
        if let Some(advised) = advised {
            stats.longest_retry_after = stats.longest_retry_after.max(advised);
        }
    });
    if let Some(wait) = outcome.next_delay {
        note_wait(wait);
    }
}

/// Run `pass` and return its result with what was counted while it ran. The figures survive a
/// failed pass.
pub(crate) async fn collect<T>(pass: impl Future<Output = T>) -> (T, SyncStats) {
    let tally = Arc::new(Mutex::new(SyncStats::default()));
    let result = TALLY.scope(Arc::clone(&tally), pass).await;
    let stats = *tally.lock().unwrap_or_else(PoisonError::into_inner);
    (result, stats)
}
