//! Keep an idle chat's prompt cache alive. A provider that caches for an hour counts that hour from
//! the last request that used the entry. A person who comes back later than that pays for the whole
//! history again at the write price. Asking for the same history once more, with no output, costs one
//! cache read and starts the hour again. Which chats are worth it follows from the model's prices
//! alone, never from its name.

use std::time::{Duration, Instant, SystemTime};

use crate::usage::ModelPrices;

/// How long after the start of the last request the history is used again. The hour runs from the
/// start of a request, so this leaves five minutes for a slow or repeated one.
const AFTER: Duration = Duration::from_secs(55 * 60);
/// Past this age the entry is gone, and a ping would pay the write it is there to avoid: the
/// machine slept.
const GONE: Duration = Duration::from_secs(59 * 60);
/// Pings may cost at most this share of the rebuild they avoid, in case nobody comes back.
const SHARE: f64 = 0.25;
const MOST_PINGS: u32 = 8;
/// A shorter history costs too little to rebuild.
const LEAST_TOKENS: u64 = 10_000;

/// How many times in a row a cached history of `tokens` is worth keeping alive.
fn pings_worth(prices: &ModelPrices, tokens: u64) -> u32 {
    let Some((read, write)) = prices.cache_per_1k else {
        return 0;
    };
    if !prices.priced || read <= 0.0 || tokens < LEAST_TOKENS {
        return 0;
    }
    let rebuild = write * crate::usage::ONE_HOUR_CACHE_WRITE_FACTOR;
    ((rebuild * SHARE / read) as u32).min(MOST_PINGS)
}

/// The cached history of a chat that waits for its person.
#[derive(Debug, Clone, Copy)]
pub struct WarmCache {
    used: Instant,
    used_at: SystemTime,
    tokens: u64,
    pings_left: u32,
}

impl WarmCache {
    /// `None` when the history is not worth keeping. `used` is the start of the request that last
    /// read or wrote it.
    pub fn new(
        used: (Instant, SystemTime),
        tokens: u64,
        prices: &ModelPrices,
    ) -> Option<Self> {
        let pings_left = pings_worth(prices, tokens);
        (pings_left > 0).then_some(Self {
            used: used.0,
            used_at: used.1,
            tokens,
            pings_left,
        })
    }

    /// `after_secs` is the host's own interval, if it set one.
    pub fn due_in(&self, after_secs: Option<u64>) -> Duration {
        after(after_secs).saturating_sub(self.used.elapsed())
    }

    /// The clock that runs while the machine sleeps decides.
    pub fn is_gone(&self) -> bool {
        self.used_at.elapsed().unwrap_or_default() >= GONE
    }

    /// After a ping that began at `used` and read `read` tokens. `None` ends the pings: the history
    /// was not read as it was kept, or they have cost their share.
    pub fn pinged(self, used: (Instant, SystemTime), read: u64) -> Option<Self> {
        let pings_left = self.pings_left - 1;
        (pings_left > 0 && read * 10 >= self.tokens * 9).then_some(Self {
            used: used.0,
            used_at: used.1,
            pings_left,
            ..self
        })
    }
}

fn after(after_secs: Option<u64>) -> Duration {
    after_secs.map_or(AFTER, Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prices(input: f64, read: f64) -> ModelPrices {
        ModelPrices {
            prompt_per_1k: input,
            completion_per_1k: input * 5.0,
            priced: true,
            cache_per_1k: Some((read, input * 1.25)),
            long_context_tier: None,
        }
    }

    #[test]
    fn the_prices_decide() {
        // A read at a tenth of the input price: the rebuild costs 20 reads, a quarter of it is 5.
        assert_eq!(pings_worth(&prices(0.0001, 0.00001), 50_000), 5);
        // At a twentieth: 40 reads, a quarter is 10, more than the limit.
        assert_eq!(pings_worth(&prices(0.002, 0.0001), 50_000), MOST_PINGS);
        // A read as dear as the input: never.
        assert_eq!(pings_worth(&prices(0.002, 0.002), 50_000), 0);
        assert_eq!(pings_worth(&prices(0.002, 0.0001), 5_000), 0);
        let unknown = ModelPrices {
            priced: false,
            ..prices(0.002, 0.0001)
        };
        assert_eq!(pings_worth(&unknown, 50_000), 0);
    }

    #[test]
    fn a_ping_that_did_not_read_the_history_is_the_last() {
        let now = (Instant::now(), SystemTime::now());
        let warm = || WarmCache::new(now, 50_000, &prices(0.0001, 0.00001)).unwrap();
        assert_eq!(warm().pinged(now, 50_000).unwrap().pings_left, 4);
        assert!(warm().pinged(now, 20_000).is_none());
        let mut left = Some(warm());
        for _ in 0..5 {
            left = left.unwrap().pinged(now, 50_000);
        }
        assert!(left.is_none());
        let slept = (now.0, SystemTime::now() - Duration::from_secs(2 * 3600));
        assert!(WarmCache::new(slept, 50_000, &prices(0.0001, 0.00001))
            .unwrap()
            .is_gone());
    }
}
