//! How much one device may send at once.

pub const BURST_BYTES: i64 = 32 * 1024 * 1024;
const BYTES_PER_MS: i64 = 16 * 1024;

/// What a device may still send, filled again as time passes.
pub struct Bucket {
    left: i64,
    at: i64,
    /// The device was told that it is held back.
    pub told: bool,
}

impl Bucket {
    pub fn new(now: i64) -> Bucket {
        Bucket {
            left: BURST_BYTES,
            at: now,
            told: false,
        }
    }

    pub fn take(&mut self, size: i64, now: i64) -> bool {
        let filled = (now - self.at).max(0).saturating_mul(BYTES_PER_MS);
        self.left = self.left.saturating_add(filled).min(BURST_BYTES);
        self.at = now;
        let enough = self.left >= size;
        if enough {
            self.left -= size;
        }
        enough
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_that_sent_its_burst_waits_and_is_let_through_again() {
        let mut bucket = Bucket::new(1000);
        assert!(bucket.take(BURST_BYTES, 1000));
        assert!(!bucket.take(1, 1000));
        assert!(!bucket.take(BYTES_PER_MS + 1, 1001));
        assert!(bucket.take(BYTES_PER_MS, 1001));
        assert!(
            !bucket.take(BURST_BYTES + 1, i64::MAX),
            "it never holds more than the burst"
        );
        assert!(bucket.take(BURST_BYTES, i64::MAX));
    }
}
