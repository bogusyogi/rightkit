//! One question at a time about a shortcut another program holds: each shortcut is asked about
//! at most once per process, and the answer is stored by the host.

use std::sync::{Mutex, PoisonError};

/// `stored` read against the host's two values: `Some(true)` to keep the shortcut,
/// `Some(false)` to leave it, `None` when unanswered.
pub fn stored_answer(stored: Option<&str>, keep: &str, leave: &str) -> Option<bool> {
    let stored = stored?;
    if stored == keep {
        Some(true)
    } else if stored == leave {
        Some(false)
    } else {
        None
    }
}

/// Which shortcuts have been asked about, and the one whose question is up.
pub struct ConflictAsk<K> {
    asked: Mutex<Vec<K>>,
    current: Mutex<Option<K>>,
}

impl<K: Copy + PartialEq> ConflictAsk<K> {
    pub const fn new() -> Self {
        Self {
            asked: Mutex::new(Vec::new()),
            current: Mutex::new(None),
        }
    }

    /// True when the host should show the question for `key` now: it is unanswered, was not
    /// asked about before and no other question is up.
    pub fn begin(&self, key: K, answered: bool) -> bool {
        if answered
            || self
                .asked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&key)
        {
            return false;
        }
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if current.is_some() {
            return false;
        }
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(key);
        *current = Some(key);
        true
    }

    /// Ends the question that is up and returns what it was about.
    pub fn finish(&self) -> Option<K> {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl<K: Copy + PartialEq> Default for ConflictAsk<K> {
    fn default() -> Self {
        Self::new()
    }
}
