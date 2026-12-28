//! How much one device may send at once, and all of them in a month.

pub const BURST_BYTES: i64 = 32 * 1024 * 1024;
const BYTES_PER_MS: i64 = 16 * 1024;

/// The month's allowance `gigabytes` names; `None` when it is no amount above zero.
pub fn monthly_bytes(gigabytes: &str) -> Option<i64> {
    let amount: f64 = gigabytes.trim().parse().ok()?;
    (amount.is_finite() && amount > 0.0).then_some((amount * 1e9) as i64)
}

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
    fn a_monthly_allowance_is_a_number_above_zero() {
        assert_eq!(monthly_bytes(" 50 "), Some(50_000_000_000));
        assert_eq!(monthly_bytes("0.5"), Some(500_000_000));
        for text in ["", "50 GB", "0", "-1", "NaN", "inf"] {
            assert_eq!(monthly_bytes(text), None, "{text:?}");
        }
    }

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
