//! Concealed secret copies that clear themselves. Once a copy returns, the process keeps only a
//! keyed digest of the copied value, used to clear the clipboard only while it still holds that
//! value. The text is held briefly while it is written, then wiped on a best-effort basis.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::BuildHasher;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use zeroize::Zeroize;

use super::{concealed_content, concealed_supported, imp, write, Board};

const MIN_CLEAR_AFTER: Duration = Duration::from_secs(5);
const MAX_CLEAR_AFTER: Duration = Duration::from_secs(10 * 60);
const CLEAR_RETRY: Duration = Duration::from_secs(1);
const UNSUPPORTED: &str = "rich clipboard is not implemented on this platform";

/// Keyed digest of one copied value. The key is per copy. The 64-bit digest can collide in
/// principle; a collision would clear a different value that happens to hash the same.
struct Verifier {
    hasher: RandomState,
    digest: u64,
}

impl Verifier {
    fn new(text: &str) -> Self {
        let hasher = RandomState::new();
        let digest = hasher.hash_one(text);
        Self { hasher, digest }
    }

    fn matches(&self, current: Option<&str>) -> bool {
        current.map(|t| self.hasher.hash_one(t)) == Some(self.digest)
    }
}

/// The pending copy. Dropping `_wake` disconnects its timer thread, which then exits.
struct Pending {
    id: u64,
    _wake: Sender<()>,
    verifier: Arc<Verifier>,
}

struct State {
    next_id: u64,
    pending: Option<Pending>,
}

static STATE: Mutex<State> = Mutex::new(State {
    next_id: 0,
    pending: None,
});

fn lock_state() -> MutexGuard<'static, State> {
    // A panic cannot leave the state half-updated in a way that matters here, and clearing must
    // still be possible, so a poisoned lock is taken over rather than refused.
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Clear the general clipboard only if it still holds the value `verifier` was made from.
fn clear_if_still_copied(verifier: &Verifier) -> Result<bool, String> {
    imp::clear_if(&Board::General, |current| verifier.matches(current))
}

/// Clear the pending copy when `only` is `None` or names it. Runs under the state lock, so a
/// concurrent copy cannot interleave with the clear.
fn clear_pending(only: Option<u64>) -> Result<bool, String> {
    let mut state = lock_state();
    let verifier = match (&state.pending, only) {
        (Some(pending), Some(id)) if pending.id != id => return Ok(false),
        (Some(pending), _) => Arc::clone(&pending.verifier),
        (None, _) => return Ok(false),
    };
    // The pending copy is kept when the clear fails, so the timer can retry it.
    let cleared = clear_if_still_copied(&verifier)?;
    state.pending = None;
    Ok(cleared)
}

/// Timer body: waits `clear_after`, then clears only if this copy is still the pending one. A
/// replaced or cancelled copy disconnects `cancelled` and returns without touching the clipboard.
fn expire(id: u64, cancelled: Receiver<()>, clear_after: Duration, verifier: Arc<Verifier>) {
    if !matches!(
        cancelled.recv_timeout(clear_after),
        Err(RecvTimeoutError::Timeout)
    ) {
        return;
    }
    loop {
        let mut state = lock_state();
        if !state.pending.as_ref().is_some_and(|p| p.id == id) {
            return;
        }
        // A failed clear keeps this copy pending and retries until it clears or is replaced.
        if clear_if_still_copied(&verifier).is_ok() {
            state.pending = None;
            return;
        }
        drop(state);
        if !matches!(
            cancelled.recv_timeout(CLEAR_RETRY),
            Err(RecvTimeoutError::Timeout)
        ) {
            return;
        }
    }
}

/// A secret written by [`copy_secret`]. Dropping it does not cancel the timer; use
/// [`SecretCopy::clear_now`] to clear early.
pub struct SecretCopy {
    id: u64,
}

impl SecretCopy {
    /// Clear the clipboard now if this copy is still pending and the clipboard still holds it.
    /// Returns `Ok(true)` when cleared; `Ok(false)` when this copy was replaced or already cleared.
    /// An `Err` leaves the copy pending for its timer to retry.
    pub fn clear_now(&self) -> Result<bool, String> {
        clear_pending(Some(self.id))
    }
}

impl fmt::Debug for SecretCopy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretCopy { .. }")
    }
}

/// Copy `text` to the general clipboard as a concealed value that is cleared `clear_after` later,
/// unless the clipboard has changed by then. A later copy replaces an earlier pending timer.
/// `clear_after` must be between 5 seconds and 10 minutes.
pub fn copy_secret(text: &str, clear_after: Duration) -> Result<SecretCopy, String> {
    if clear_after < MIN_CLEAR_AFTER || clear_after > MAX_CLEAR_AFTER {
        return Err("clear_after must be between 5 seconds and 10 minutes".into());
    }
    if text.is_empty() {
        return Err("there is no secret to copy".into());
    }
    if !concealed_supported() {
        return Err(UNSUPPORTED.into());
    }
    let mut state = lock_state();
    state.next_id = state.next_id.wrapping_add(1);
    let id = state.next_id;
    let verifier = Arc::new(Verifier::new(text));
    let (wake, cancelled) = mpsc::channel::<()>();
    let timer_verifier = Arc::clone(&verifier);
    let _timer = std::thread::Builder::new()
        .name("rightkit-clipboard-clear".into())
        .spawn(move || expire(id, cancelled, clear_after, timer_verifier))
        .map_err(|e| format!("could not start the clipboard clear timer: {e}"))?;
    // A refused write leaves the clipboard as it was, so the earlier pending copy stays armed; the
    // new timer exits when `wake` drops here.
    let mut content = concealed_content(text);
    let written = write(&Board::General, &content);
    // The platform clipboard API makes its own copies, which this cannot reach.
    content.text.zeroize();
    written?;
    // Assigning drops the earlier `Pending`, which disconnects its timer.
    state.pending = Some(Pending {
        id,
        _wake: wake,
        verifier,
    });
    Ok(SecretCopy { id })
}

/// Clear the pending secret now, if one is still on the clipboard. Returns `Ok(true)` when it was
/// cleared, and `Ok(false)` when nothing was pending or the clipboard had changed. An `Err` means
/// the clear failed and the copy stays pending for its timer to retry.
pub fn on_exit() -> Result<bool, String> {
    clear_pending(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_secret_refuses_a_clear_time_outside_the_bounds() -> Result<(), String> {
        assert!(copy_secret("synthetic-secret", Duration::from_secs(4)).is_err());
        assert!(copy_secret("synthetic-secret", Duration::from_secs(601)).is_err());
        assert!(copy_secret("synthetic-secret", Duration::ZERO).is_err());
        Ok(())
    }

    #[test]
    fn copy_secret_refuses_an_empty_secret() -> Result<(), String> {
        assert!(copy_secret("", Duration::from_secs(30)).is_err());
        Ok(())
    }

    #[test]
    fn verifier_matches_only_the_copied_text() -> Result<(), String> {
        let verifier = Verifier::new("synthetic-secret-1");
        assert!(verifier.matches(Some("synthetic-secret-1")));
        assert!(!verifier.matches(Some("synthetic-secret-2")));
        assert!(!verifier.matches(Some("")));
        assert!(!verifier.matches(None));
        Ok(())
    }

    #[test]
    fn a_stale_copy_clears_nothing() -> Result<(), String> {
        // Id 0 is never issued (ids start at 1), so this handle is never the pending copy.
        let stale = SecretCopy { id: 0 };
        assert_eq!(stale.clear_now(), Ok(false));
        assert_eq!(format!("{stale:?}"), "SecretCopy { .. }");
        Ok(())
    }

    #[test]
    fn on_exit_with_nothing_pending_clears_nothing() -> Result<(), String> {
        assert_eq!(on_exit(), Ok(false));
        Ok(())
    }
}
