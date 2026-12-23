//! Conversations a phone asked to hear back from: one watch per phone and chat, bounded and
//! expiring. What counts as a reply, and reading the chat, are the host's.

use std::sync::{Mutex, MutexGuard};

/// The chat could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

pub trait ChatSource<R> {
    /// The newest reply in `chat`, none when it has none.
    fn newest_reply(&self, chat: &str) -> Result<Option<R>, Unreadable>;
    /// The chats still being written, none when that cannot be told.
    fn busy_chats(&self) -> Option<Vec<String>>;
}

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

    /// A watch that starts from the reply the chat shows now. It is not added until [`Self::add`].
    pub fn begin(
        &self,
        source: &dyn ChatSource<R>,
        computer: &str,
        phone: &str,
        chat: &str,
        now_ms: u64,
    ) -> Result<ReplyWatch<R>, Unreadable> {
        let before = source.newest_reply(chat)?;
        Ok(ReplyWatch {
            computer: computer.to_string(),
            phone: phone.to_string(),
            chat: chat.to_string(),
            before,
            since_ms: now_ms,
        })
    }

    /// The phone read an answer in `chat`: its watch ends when `shown` says the phone saw the
    /// newest reply, that reply is new, and the chat has finished writing.
    pub fn read(
        &self,
        source: &dyn ChatSource<R>,
        phone: &str,
        chat: &str,
        shown: impl FnOnce(&R) -> bool,
    ) {
        let Some(watch) = self.find(phone, chat) else {
            return;
        };
        let seen = matches!(source.newest_reply(chat), Ok(Some(reply))
            if Some(&reply) != watch.before.as_ref() && shown(&reply));
        if seen
            && source
                .busy_chats()
                .is_some_and(|busy| !busy.contains(&watch.chat))
        {
            self.remove(&watch);
        }
    }

    /// Hands `send` every live watch whose chat has a new reply and has finished writing. `send`
    /// returns true to try again later; otherwise the watch ends.
    pub fn pass(
        &self,
        source: &dyn ChatSource<R>,
        now_ms: u64,
        phones: &[String],
        mut send: impl FnMut(&ReplyWatch<R>) -> bool,
    ) {
        let answered: Vec<ReplyWatch<R>> = self
            .live(now_ms, phones)
            .into_iter()
            .filter(|w| {
                matches!(source.newest_reply(&w.chat), Ok(Some(reply))
                    if Some(&reply) != w.before.as_ref())
            })
            .collect();
        if answered.is_empty() {
            return;
        }
        let Some(busy) = source.busy_chats() else {
            return;
        };
        for watch in answered {
            if busy.contains(&watch.chat) || !self.contains(&watch) {
                continue;
            }
            if !send(&watch) {
                self.remove(&watch);
            }
        }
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
