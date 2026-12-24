//! What a host holds between preparing a join offer and admitting the joiner: the token secrets it
//! made (short-lived, used once) and the signed admissions waiting for their pairing. Both are
//! bounded; the oldest entry makes room. The host runs the owner check and words the refusals.

use crate::circle::{TokenGrant, secret_hash};
use std::sync::{Mutex, MutexGuard};

/// Most prepared secrets, and most waiting admissions, held at once.
pub const HELD_CAP: usize = 8;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Secrets of join offers that wait for the owner's signature.
pub struct PreparedSecrets(Mutex<Vec<(String, [u8; 32], u64)>>);

impl PreparedSecrets {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    /// Holds `secret` for `pairing_id` until `now_ms + ttl_ms`.
    pub fn keep(&self, pairing_id: &str, secret: [u8; 32], now_ms: u64, ttl_ms: u64) {
        let mut held = lock(&self.0);
        held.retain(|(_, _, until)| *until > now_ms);
        if held.len() >= HELD_CAP {
            held.remove(0);
        }
        held.push((
            pairing_id.to_string(),
            secret,
            now_ms.saturating_add(ttl_ms),
        ));
    }

    /// The live secret of `pairing_id`; it is given out once.
    pub fn take(&self, pairing_id: &str, now_ms: u64) -> Option<[u8; 32]> {
        let mut held = lock(&self.0);
        held.retain(|(_, _, until)| *until > now_ms);
        let at = held.iter().position(|(id, _, _)| id == pairing_id)?;
        Some(held.remove(at).1)
    }
}

impl Default for PreparedSecrets {
    fn default() -> Self {
        Self::new()
    }
}

/// Signed admissions waiting for their pairing to reach the decision, one per pairing id.
pub struct PendingAdmissions<T>(Mutex<Vec<(String, T)>>);

impl<T> PendingAdmissions<T> {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    pub fn keep(&self, pairing_id: &str, admission: T) {
        let mut held = lock(&self.0);
        held.retain(|(id, _)| id != pairing_id);
        if held.len() >= HELD_CAP {
            held.remove(0);
        }
        held.push((pairing_id.to_string(), admission));
    }

    pub fn take(&self, pairing_id: &str) -> Option<T> {
        let mut held = lock(&self.0);
        let at = held.iter().position(|(id, _)| id == pairing_id)?;
        Some(held.remove(at).1)
    }

    pub fn forget(&self, pairing_id: &str) {
        lock(&self.0).retain(|(id, _)| id != pairing_id);
    }
}

impl<T> Default for PendingAdmissions<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Why a signed join approval was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantRefusal {
    /// Not exactly one grant, no live prepared secret, or a secret that does not match.
    Unknown,
    /// The approval was for the other member class (guest or member).
    ScopeMismatch,
}

/// The one grant an owner approval signed, with the secret prepared for it. The member class is
/// checked before the secret is used up.
pub fn redeem_prepared(
    grants: &[TokenGrant],
    guest: bool,
    prepared: &PreparedSecrets,
    now_ms: u64,
) -> Result<(TokenGrant, [u8; 32]), GrantRefusal> {
    let [grant] = grants else {
        return Err(GrantRefusal::Unknown);
    };
    if (grant.member_class == "guest") != guest {
        return Err(GrantRefusal::ScopeMismatch);
    }
    let secret = prepared
        .take(&grant.pairing_id, now_ms)
        .ok_or(GrantRefusal::Unknown)?;
    if secret_hash(&secret) != grant.secret_hash {
        return Err(GrantRefusal::Unknown);
    }
    Ok((grant.clone(), secret))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prepared_secret_is_given_once_and_expires() {
        let held = PreparedSecrets::new();
        held.keep("a", [1; 32], 0, 10);
        assert_eq!(held.take("a", 9), Some([1; 32]));
        assert_eq!(held.take("a", 9), None);
        held.keep("b", [2; 32], 0, 10);
        assert_eq!(held.take("b", 10), None);
    }

    #[test]
    fn the_oldest_admission_makes_room() {
        let held = PendingAdmissions::new();
        for n in 0..=HELD_CAP {
            held.keep(&n.to_string(), n);
        }
        assert_eq!(held.take("0"), None);
        held.keep("1", 100);
        assert_eq!(held.take("1"), Some(100));
        held.forget("2");
        assert_eq!(held.take("2"), None);
        assert_eq!(held.take("3"), Some(3));
    }
}
