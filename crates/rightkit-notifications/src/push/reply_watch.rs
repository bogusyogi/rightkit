//! Conversations a phone asked to hear back from: one watch per phone and chat, bounded and
//! expiring. What counts as a reply, and reading the chat, are the host's.

use std::sync::{Mutex, MutexGuard};

#[derive(Clone, PartialEq)]
pub struct ReplyWatch<R> {
    pub computer: String,
    pub phone: String,
    pub chat: String,
    /// The newest reply when the watch began.
    pub before: Option<R>,
    pub since_ms: u64,
}

pub struct ReplyWatches<R> {
    rows: Mutex<Vec<ReplyWatch<R>>>,
    max: usize,
    keep_ms: u64,
}

impl<R: Clone + PartialEq> ReplyWatches<R> {
    pub const fn new(max: usize, keep_ms: u64) -> Self {
        ReplyWatches {
            rows: Mutex::new(Vec::new()),
            max,
            keep_ms,
        }
    }

    fn rows(&self) -> MutexGuard<'_, Vec<ReplyWatch<R>>> {
        self.rows.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Replaces the watch for the same phone and chat; when full, the oldest entry goes.
    pub fn add(&self, watch: ReplyWatch<R>) {
        let mut rows = self.rows();
        rows.retain(|w| w.phone != watch.phone || w.chat != watch.chat);
        if rows.len() >= self.max {
            rows.remove(0);
        }
        rows.push(watch);
    }

    pub fn find(&self, phone: &str, chat: &str) -> Option<ReplyWatch<R>> {
        self.rows()
            .iter()
            .find(|w| w.phone == phone && w.chat == chat)
            .cloned()
    }

    pub fn contains(&self, watch: &ReplyWatch<R>) -> bool {
        self.rows().contains(watch)
    }

    pub fn remove(&self, watch: &ReplyWatch<R>) {
        self.rows().retain(|w| w != watch);
    }

    /// Drops expired watches and those of phones not in `phones`, and returns the rest.
    pub fn live(&self, now_ms: u64, phones: &[String]) -> Vec<ReplyWatch<R>> {
        let mut rows = self.rows();
        rows.retain(|w| {
            now_ms.saturating_sub(w.since_ms) < self.keep_ms && phones.contains(&w.phone)
        });
        rows.clone()
    }
}
