//! A Cloudflare permission that could not be revoked, kept in memory so that only the revocation can be tried again.
//! Never written anywhere and never given out.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::cloudflare::Grant;

/// With a sweep once a minute, nothing is kept longer than 15 minutes.
const HOLD_MS: i64 = 14 * 60_000;
/// Of one kind of key (what stands before its `|`), so that recoveries cannot take the room of accounts.
const MAX_KEYS: usize = 1000;
/// Of one account: each failed try leaves one.
const MAX_EACH: usize = 5;

struct Held {
    grant: Arc<Grant>,
    until_ms: i64,
}

/// Shared between the requests of one running service. A restart drops everything in it.
#[derive(Clone, Default)]
pub struct HeldPermissions(Arc<Mutex<BTreeMap<String, Vec<Held>>>>);

impl HeldPermissions {
    fn held(&self) -> MutexGuard<'_, BTreeMap<String, Vec<Held>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Drop what has been kept long enough.
    pub fn drop_expired(&self, now_ms: i64) {
        self.held().retain(|_, each| {
            each.retain(|held| held.until_ms > now_ms);
            !each.is_empty()
        });
    }

    /// Keep `grant` under `key`, beside what is there. The time it is dropped, or `None` when there is no room.
    pub(crate) fn keep(&self, key: String, grant: Grant, now_ms: i64) -> Option<i64> {
        self.drop_expired(now_ms);
        let mut held = self.held();
        let kind = key.split('|').next().unwrap_or_default().to_owned() + "|";
        let of_kind = held.keys().filter(|k| k.starts_with(&kind)).count();
        if of_kind >= MAX_KEYS && !held.contains_key(&key) {
            return None;
        }
        let each = held.entry(key).or_default();
        if each.len() >= MAX_EACH {
            return None;
        }
        let until_ms = now_ms.saturating_add(HOLD_MS);
        let grant = Arc::new(grant);
        each.push(Held { grant, until_ms });
        Some(until_ms)
    }

    /// What is kept under `key`. It stays there until [`Self::release`], so that a second request made meanwhile is
    /// not told there is nothing left.
    pub(crate) fn get(&self, key: &str, now_ms: i64) -> Vec<(Arc<Grant>, i64)> {
        self.drop_expired(now_ms);
        let held = self.held();
        held.get(key)
            .into_iter()
            .flatten()
            .map(|held| (Arc::clone(&held.grant), held.until_ms))
            .collect()
    }

    /// Forget `grant`.
    pub(crate) fn release(&self, key: &str, grant: &Arc<Grant>) {
        let mut held = self.held();
        if let Some(each) = held.get_mut(key) {
            each.retain(|h| !Arc::ptr_eq(&h.grant, grant));
            if each.is_empty() {
                held.remove(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant() -> Grant {
        Grant {
            access_token: "made-up-access".to_owned(),
            refresh_token: None,
        }
    }

    #[test]
    fn each_failed_try_is_held_until_it_is_released_or_its_time_is_over() {
        let held = HeldPermissions::default();
        assert_eq!(held.keep("a".to_owned(), grant(), 0), Some(HOLD_MS));
        assert_eq!(held.keep("a".to_owned(), grant(), 5), Some(HOLD_MS + 5));
        assert!(held.get("b", 5).is_empty());
        let both = held.get("a", 5);
        assert_eq!(both.len(), 2);
        if let Some((first, _)) = both.first() {
            held.release("a", first);
        }
        assert_eq!(held.get("a", 5).len(), 1);
        assert!(held.get("a", HOLD_MS + 5).is_empty());
        for _ in 0..MAX_EACH {
            assert!(held.keep("a".to_owned(), grant(), 0).is_some());
        }
        assert_eq!(held.keep("a".to_owned(), grant(), 0), None);
    }

    #[test]
    fn recoveries_do_not_take_the_room_of_accounts() {
        let held = HeldPermissions::default();
        for n in 0..MAX_KEYS {
            assert!(held.keep(format!("recovery|{n}"), grant(), 0).is_some());
        }
        assert_eq!(held.keep("recovery|more".to_owned(), grant(), 0), None);
        assert!(held.keep("account|a".to_owned(), grant(), 0).is_some());
    }
}
