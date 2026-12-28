//! How large an envelope may be, how many may wait, and how fast one device may send.

pub const MAX_ENVELOPE_BYTES: usize = 16 * 1024;
pub const MAX_WAITING: i64 = 32;
pub const MAX_WAITING_BYTES: i64 = 256 * 1024;
pub const TTL_MS: i64 = 60_000;
const BURST: i64 = 32;
const REFILL_MS: i64 = 1000;

/// Whether one more envelope of `size` bytes may wait beside `count` of `bytes` together.
pub fn fits(count: i64, bytes: i64, size: usize) -> bool {
    count < MAX_WAITING && bytes + size as i64 <= MAX_WAITING_BYTES
}

/// What one device may still send, filled again as time passes.
pub struct Bucket {
    left: i64,
    at: i64,
}

impl Bucket {
    pub fn new(now: i64) -> Bucket {
        Bucket {
            left: BURST,
            at: now,
        }
    }

    pub fn take(&mut self, now: i64) -> bool {
        let filled = (now - self.at).max(0) / REFILL_MS;
        self.left = self.left.saturating_add(filled).min(BURST);
        self.at = if self.left == BURST {
            now
        } else {
            self.at + filled * REFILL_MS
        };
        let enough = self.left > 0;
        if enough {
            self.left -= 1;
        }
        enough
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_holds_32_envelopes_and_256_kib() {
        assert!(fits(31, 0, 1));
        assert!(!fits(32, 0, 1));
        assert!(fits(1, MAX_WAITING_BYTES - 10, 10));
        assert!(!fits(1, MAX_WAITING_BYTES - 10, 11));
    }

    #[test]
    fn a_device_sends_a_burst_and_then_one_a_second() {
        let mut bucket = Bucket::new(0);
        assert!((0..BURST).all(|_| bucket.take(0)));
        assert!(!bucket.take(999));
        assert!(bucket.take(1000));
        assert!(!bucket.take(1000));
    }
}
