//! Alerts another service raises by id, such as a hub's drive warnings: each is raised at most
//! once per process.

use crate::toasts::{RecentIds, plain};
use std::sync::{Mutex, PoisonError};

const KEPT: usize = 32;
const MESSAGE_CHARS: usize = 200;

pub struct HubAlerts {
    seen: Mutex<RecentIds>,
}

impl Default for HubAlerts {
    fn default() -> Self {
        Self::new()
    }
}

impl HubAlerts {
    pub const fn new() -> Self {
        Self {
            seen: Mutex::new(RecentIds::new()),
        }
    }

    /// The id seen last.
    pub fn last_id(&self) -> Option<String> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last()
            .map(str::to_string)
    }

    /// The text to raise for the alert `id`: its message without control characters and cut to
    /// length, or `None` when the id was seen before, or notifications or this kind of alert are
    /// off. The id counts as seen either way.
    pub fn take(
        &self,
        id: &str,
        message: &str,
        notifications: bool,
        kind_on: bool,
    ) -> Option<String> {
        let first = self
            .seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .first_sight(id, KEPT);
        (first && notifications && kind_on).then(|| plain(message, MESSAGE_CHARS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alert_is_raised_once_and_cut() {
        let alerts = HubAlerts::new();
        let long = "a\n".repeat(300);
        assert_eq!(alerts.take("1", &long, true, true), Some("a".repeat(200)));
        assert_eq!(alerts.take("1", "again", true, true), None);
        assert_eq!(alerts.last_id().as_deref(), Some("1"));
    }

    #[test]
    fn an_unwanted_alert_still_counts_as_seen() {
        let alerts = HubAlerts::new();
        assert_eq!(alerts.take("2", "x", false, true), None);
        assert_eq!(alerts.take("2", "x", true, true), None);
        assert_eq!(alerts.last_id().as_deref(), Some("2"));
    }

    #[test]
    fn both_settings_must_be_on() {
        let alerts = HubAlerts::new();
        assert_eq!(alerts.take("3", "x", true, false), None);
        assert_eq!(alerts.take("4", "x", false, false), None);
        assert_eq!(alerts.take("5", "x", true, true).as_deref(), Some("x"));
    }
}
