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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeat_waits_five_minutes() {
        let mut toasts = RecentToasts::new();
        assert!(toasts.allow("a", "b", 10));
        assert!(!toasts.allow("a", "b", 309));
        assert!(toasts.allow("a", "c", 309));
        assert!(toasts.allow("a", "b", 310));
    }
}
