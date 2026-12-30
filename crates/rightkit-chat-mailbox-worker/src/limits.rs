//! What one sender and the whole mailbox may hold. Settings can only tighten the retention, never lengthen it.

use rightkit_chat_mailbox::protocol::MAX_RETENTION_SECS;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub retention_secs: u64,
    /// New messages from one sender in a minute.
    pub per_minute: i64,
    /// Messages of one sender waiting to be confirmed, and their bytes.
    pub held_per_sender: i64,
    pub held_bytes_per_sender: i64,
    /// Messages of one sender remembered at all, so that a repeat is known.
    pub records_per_sender: i64,
    /// Bytes waiting for everybody.
    pub held_bytes: i64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            retention_secs: MAX_RETENTION_SECS,
            per_minute: 60,
            held_per_sender: 200,
            held_bytes_per_sender: 4 * 1024 * 1024,
            records_per_sender: 5000,
            held_bytes: 32 * 1024 * 1024,
        }
    }
}

impl Limits {
    pub fn from_settings(setting: impl Fn(&str) -> Option<String>) -> Limits {
        let base = Limits::default();
        let number = |name: &str, fallback: i64| {
            setting(name)
                .and_then(|text| text.parse::<i64>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(fallback)
        };
        Limits {
            retention_secs: (number("RETENTION_SECS", base.retention_secs as i64) as u64)
                .min(MAX_RETENTION_SECS),
            per_minute: number("RATE_PER_MINUTE", base.per_minute),
            held_per_sender: number("HELD_PER_SENDER", base.held_per_sender),
            held_bytes_per_sender: number("HELD_BYTES_PER_SENDER", base.held_bytes_per_sender),
            records_per_sender: number("RECORDS_PER_SENDER", base.records_per_sender),
            held_bytes: number("HELD_BYTES", base.held_bytes),
        }
    }
}
