//! Work that runs when a session is deleted. The crate that keeps state per session registers
//! its clean-up here, so the code that deletes a session need not know that crate.
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

/// One clean-up: given the deleted session's id, drop what was kept for it.
pub type SessionDeleted = fn(String) -> Pin<Box<dyn Future<Output = ()> + Send>>;

static ON_DELETED: Mutex<Vec<SessionDeleted>> = Mutex::new(Vec::new());

/// Register `hook` to run for every deleted session. Registering the same function again does
/// nothing.
pub fn on_session_deleted(hook: SessionDeleted) {
    let mut hooks = ON_DELETED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !hooks.iter().any(|known| std::ptr::fn_addr_eq(*known, hook)) {
        hooks.push(hook);
    }
}

/// Run every registered clean-up for the deleted session `session_id`.
pub async fn session_deleted(session_id: &str) {
    let hooks = ON_DELETED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    for hook in hooks {
        hook(session_id.to_string()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SEEN: AtomicUsize = AtomicUsize::new(0);

    fn count(_session_id: String) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async {
            SEEN.fetch_add(1, Ordering::SeqCst);
        })
    }

    #[tokio::test]
    async fn a_clean_up_registered_twice_runs_once_for_a_deleted_session() {
        on_session_deleted(count);
        on_session_deleted(count);
        session_deleted("gone").await;
        assert_eq!(SEEN.load(Ordering::SeqCst), 1);
    }
}
