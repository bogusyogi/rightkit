//! What `popup.offer` named, so `popup.keep` changes nothing it did not. An offer belongs to the browser key that asked
//! for it. Ids and revisions only, no secret, in memory only.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The most offers one browser holds for one origin, and over all origins: the oldest makes room. One page pushes out
/// only its own.
const MAX_PER_ORIGIN: usize = 4;
const MAX_PER_KEY: usize = 32;
/// The extension holds a sign-in for two minutes.
const OFFER_TTL: Duration = Duration::from_secs(180);

struct Offered {
    number: u64,
    key: String,
    origin: String,
    username: String,
    items: Vec<(String, u64)>,
    /// Drawn as "update this login": its one item is the login that was shown.
    update: bool,
    at: Instant,
}

/// The offers still open, oldest first.
#[derive(Default)]
pub(crate) struct Offers {
    last: u64,
    open: Vec<Offered>,
}

/// Who asks: the browser key that signed the request, and the engine's offers.
pub(crate) struct Asker<'a> {
    pub(crate) key: &'a str,
    pub(crate) offers: &'a Mutex<Offers>,
}

impl Asker<'_> {
    pub(crate) fn offers(&self) -> MutexGuard<'_, Offers> {
        crate::lock(self.offers)
    }
}

impl Offers {
    /// Keeps an offer of `items` (`(id, revision)`) and answers its number.
    pub(crate) fn remember(
        &mut self,
        key: &str,
        origin: &str,
        username: &str,
        items: Vec<(String, u64)>,
        now: Instant,
    ) -> u64 {
        self.open
            .retain(|one| now.saturating_duration_since(one.at) < OFFER_TTL);
        self.make_room(MAX_PER_ORIGIN, |one| one.key == key && one.origin == origin);
        self.make_room(MAX_PER_KEY, |one| one.key == key);
        self.last += 1;
        self.open.push(Offered {
            number: self.last,
            key: key.to_string(),
            origin: origin.to_string(),
            username: username.to_string(),
            items,
            update: false,
            at: now,
        });
        self.last
    }

    /// As [`Offers::remember`], for a plain update of the one login shown.
    pub(crate) fn remember_update(
        &mut self,
        key: &str,
        origin: &str,
        username: &str,
        shown: (String, u64),
        now: Instant,
    ) -> u64 {
        let number = self.remember(key, origin, username, vec![shown], now);
        if let Some(one) = self.open.last_mut() {
            one.update = true;
        }
        number
    }

    /// The login and revision the last plain update offered to this browser showed, if it is still open. An answer
    /// that names no login must mean this one.
    pub(crate) fn shown_update(
        &self,
        key: &str,
        origin: &str,
        username: &str,
        now: Instant,
    ) -> Option<&(String, u64)> {
        self.open
            .iter()
            .rev()
            .find(|one| {
                one.update
                    && now.saturating_duration_since(one.at) < OFFER_TTL
                    && one.key == key
                    && one.origin == origin
                    && one.username == username
            })?
            .items
            .first()
    }

    /// Drops the oldest of the offers `counts` picks until one more stays within `most`.
    fn make_room(&mut self, most: usize, counts: impl Fn(&Offered) -> bool) {
        while self.open.iter().filter(|one| counts(one)).count() >= most {
            let Some(oldest) = self.open.iter().position(&counts) else {
                return;
            };
            self.open.remove(oldest);
        }
    }

    /// The revision `id` had when offer `number` named it for this browser, origin and user name.
    pub(crate) fn revision(
        &self,
        number: u64,
        key: &str,
        origin: &str,
        username: &str,
        id: &str,
        now: Instant,
    ) -> Option<u64> {
        self.open
            .iter()
            .find(|one| {
                one.number == number
                    && now.saturating_duration_since(one.at) < OFFER_TTL
                    && one.key == key
                    && one.origin == origin
                    && one.username == username
            })?
            .items
            .iter()
            .find(|(item, _)| item == id)
            .map(|(_, revision)| *revision)
    }

    /// The browser locked its pop-up or is no longer paired.
    pub(crate) fn drop_key(&mut self, key: &str) {
        self.open.retain(|one| one.key != key);
    }

    /// The vault locked.
    pub(crate) fn clear(&mut self) {
        self.open.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: &str = "https://shop.example";

    fn keep(offers: &mut Offers, key: &str, origin: &str, now: Instant) -> u64 {
        offers.remember(key, origin, "u", vec![("a".to_string(), 3)], now)
    }

    fn found(offers: &Offers, number: u64, key: &str, origin: &str, now: Instant) -> Option<u64> {
        offers.revision(number, key, origin, "u", "a", now)
    }

    #[test]
    fn an_offer_is_its_browsers_own_and_ends_with_its_time() {
        let (mut offers, start) = (Offers::default(), Instant::now());
        let number = keep(&mut offers, "one", ORIGIN, start);
        assert_eq!(found(&offers, number, "one", ORIGIN, start), Some(3));
        assert_eq!(found(&offers, number, "two", ORIGIN, start), None);
        let late = start + OFFER_TTL;
        assert_eq!(found(&offers, number, "one", ORIGIN, late), None);
        offers.drop_key("one");
        assert_eq!(found(&offers, number, "one", ORIGIN, start), None);
    }

    #[test]
    fn a_page_pushes_out_only_its_own_offers() {
        let (mut offers, now) = (Offers::default(), Instant::now());
        let other_origin = keep(&mut offers, "one", "https://other.example", now);
        let other_key = keep(&mut offers, "two", ORIGIN, now);
        let first = keep(&mut offers, "one", ORIGIN, now);
        let second = keep(&mut offers, "one", ORIGIN, now);
        for _ in 1..MAX_PER_ORIGIN {
            keep(&mut offers, "one", ORIGIN, now);
        }
        assert_eq!(found(&offers, first, "one", ORIGIN, now), None);
        assert_eq!(found(&offers, second, "one", ORIGIN, now), Some(3));
        assert_eq!(found(&offers, other_key, "two", ORIGIN, now), Some(3));
        let kept = found(&offers, other_origin, "one", "https://other.example", now);
        assert_eq!(kept, Some(3));
        for site in 0..MAX_PER_KEY {
            keep(&mut offers, "one", &format!("https://{site}.example"), now);
        }
        assert_eq!(found(&offers, second, "one", ORIGIN, now), None);
        assert_eq!(found(&offers, other_key, "two", ORIGIN, now), Some(3));
    }
}
