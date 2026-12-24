//! The same words are not sent to the system's notifications twice within a short time.

/// How long, in seconds, the same notification is not repeated.
const WINDOW: u64 = 300;
const KEPT: usize = 32;

#[derive(Debug, Default)]
pub struct RecentToasts {
    sent: Vec<(String, String, u64)>,
}

impl RecentToasts {
    pub const fn new() -> Self {
        Self { sent: Vec::new() }
    }

    /// Whether this notification may be sent at `now`; records it when it may.
    pub fn allow(&mut self, title: &str, body: &str, now: u64) -> bool {
        self.sent
            .retain(|(_, _, at)| now.saturating_sub(*at) < WINDOW);
        if self
            .sent
            .iter()
            .any(|(seen_title, seen_body, _)| seen_title == title && seen_body == body)
        {
            return false;
        }
        self.sent.push((title.to_string(), body.to_string(), now));
        if self.sent.len() > KEPT {
            self.sent.remove(0);
        }
        true
    }
}

/// The ids of messages already taken, so one delivered twice is shown once.
#[derive(Debug, Default)]
pub struct RecentIds {
    seen: Vec<String>,
}

impl RecentIds {
    pub const fn new() -> Self {
        Self { seen: Vec::new() }
    }

    /// Whether `id` is new; remembers it, keeping at most `most`.
    pub fn first_sight(&mut self, id: &str, most: usize) -> bool {
        if self.seen.iter().any(|known| known == id) {
            return false;
        }
        self.seen.push(id.to_string());
        if self.seen.len() > most {
            self.seen.remove(0);
        }
        true
    }

    pub fn last(&self) -> Option<&str> {
        self.seen.last().map(String::as_str)
    }
}

/// `message` without control characters, cut to `most` characters.
pub fn plain(message: &str, most: usize) -> String {
    message
        .chars()
        .filter(|c| !c.is_control())
        .take(most)
        .collect()
}
