//! Opened URLs waiting for the page to take them: bounded, and dropped once stale.

use std::time::{Duration, Instant};

/// A queue of at most `max_queued` URLs, none older than `max_age`.
pub struct OpenedUrlQueue {
    max_queued: usize,
    max_age: Duration,
    entries: Vec<(Instant, String)>,
}

impl OpenedUrlQueue {
    pub const fn new(max_queued: usize, max_age: Duration) -> Self {
        Self {
            max_queued,
            max_age,
            entries: Vec::new(),
        }
    }

    /// Queue `url`; a full queue drops its oldest entry first.
    pub fn push_at(&mut self, now: Instant, url: String) {
        self.drop_stale(now);
        if self.entries.len() == self.max_queued {
            self.entries.remove(0);
        }
        self.entries.push((now, url));
    }

    /// Take every URL that is not stale, oldest first.
    pub fn drain_at(&mut self, now: Instant) -> Vec<String> {
        self.drop_stale(now);
        self.entries.drain(..).map(|(_, url)| url).collect()
    }

    fn drop_stale(&mut self, now: Instant) {
        let max_age = self.max_age;
        self.entries
            .retain(|(at, _)| now.saturating_duration_since(*at) <= max_age);
    }
}
