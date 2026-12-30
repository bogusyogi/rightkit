//! Who signs a request, and which phones a computer lets in.

use std::collections::HashSet;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};

const CONTEXT: &str = "rightkit-signal-v1";
const CLOCK_SLACK_MS: i64 = 5 * 60 * 1000;
const MAX_CHANGES: usize = 256;
pub const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_TIME_MS: i64 = (1 << 53) - 1;

/// Why a request was refused: the HTTP status and what it says.
pub type Refusal = (u16, &'static str);

/// The lower-case hex of exactly `N` bytes.
pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.bytes().any(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let mut out = [0; N];
    hex::decode_to_slice(text, &mut out).ok()?;
    Some(out)
}

/// The device ids named in `text`; anything else in it is ignored.
pub fn owners(text: &str) -> HashSet<String> {
    text.split([',', ' ', '\n', '\r', '\t'])
        .filter(|id| unhex::<32>(id).is_some())
        .map(str::to_owned)
        .collect()
}

/// The computer and the session a room's path names.
pub fn room(path: &str) -> Option<(&str, &str)> {
    let (host, session) = path.strip_prefix("/rooms/")?.split_once('/')?;
    unhex::<32>(host)?;
    unhex::<16>(session)?;
    Some((host, session))
}

/// The three signature headers, as sent.
pub struct Signed<'a> {
    pub key: &'a str,
    pub at: &'a str,
    pub signature: &'a str,
}

/// The device that signed this method, path and body for this address, just now.
pub fn device(
    signed: &Signed<'_>,
    address: &str,
    method: &str,
    path: &str,
    body: &[u8],
    now: i64,
) -> Result<String, Refusal> {
    let (Some(key), Some(signature)) = (unhex::<32>(signed.key), unhex::<64>(signed.signature))
    else {
        return Err((403, "not signed"));
    };
    let at: i64 = signed.at.parse().map_err(|_| (403, "not signed"))?;
    if at.abs_diff(now) > CLOCK_SLACK_MS as u64 {
        return Err((403, "signature expired"));
    }
    let digest = hex::encode(Sha256::digest(body));
    let message = format!("{CONTEXT}\n{address}\n{method}\n{path}\n{at}\n{digest}");
    let valid = VerifyingKey::from_bytes(&key).is_ok_and(|key| {
        key.verify_strict(message.as_bytes(), &Signature::from_bytes(&signature))
            .is_ok()
    });
    if !valid {
        return Err((403, "signature invalid"));
    }
    Ok(signed.key.to_owned())
}

/// One grant or removal of a phone, times in ms.
#[derive(Debug, Deserialize)]
pub struct Change {
    pub id: String,
    pub at: i64,
    #[serde(deserialize_with = "present")]
    pub until: Option<i64>,
    pub allowed: bool,
    pub turn: bool,
}

/// `null` is an answer; a missing `until` is not.
fn present<'de, D: Deserializer<'de>>(from: D) -> Result<Option<i64>, D::Error> {
    Option::deserialize(from)
}

/// The changes in a signed body.
pub fn changes(body: &[u8], now: i64) -> Result<Vec<Change>, Refusal> {
    let changes: Vec<Change> =
        serde_json::from_slice(body).map_err(|_| (400, "not a list of changes"))?;
    if changes.is_empty() || changes.len() > MAX_CHANGES {
        return Err((400, "expected 1 to 256 changes"));
    }
    let sound = |one: &Change| {
        unhex::<32>(&one.id).is_some()
            && one.at > 0
            && one.at <= now + CLOCK_SLACK_MS
            && one.until.is_none_or(|t| t.abs() <= MAX_TIME_MS)
    };
    if !changes.iter().all(sound) {
        return Err((400, "a change is malformed"));
    }
    Ok(changes)
}

/// What the ledger keeps for one computer and phone.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Grant {
    pub at: i64,
    pub until: Option<i64>,
    pub allowed: i64,
    pub turn: i64,
}

impl Grant {
    /// The latest change wins, so an old one changes nothing. One as new as the one held makes nothing longer or
    /// wider: of each part the lesser stays.
    pub fn after(old: Option<Grant>, new: &Change) -> Grant {
        let new = Grant {
            at: new.at,
            until: new.until,
            allowed: new.allowed.into(),
            turn: new.turn.into(),
        };
        match old {
            Some(old) if old.at > new.at => old,
            Some(old) if old.at == new.at => Grant {
                at: new.at,
                until: match (old.until, new.until) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                },
                allowed: old.allowed.min(new.allowed),
                turn: old.turn.min(new.turn),
            },
            _ => new,
        }
    }

    pub fn lets_in(&self, now: i64) -> bool {
        self.allowed == 1 && self.until.is_none_or(|until| until > now)
    }

    pub fn lets_relay(&self, now: i64) -> bool {
        self.lets_in(now) && self.turn == 1
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;

    #[test]
    fn a_signature_holds_for_one_address_method_path_body_and_time() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let id = hex::encode(key.verifying_key().to_bytes());
        let message = format!(
            "{CONTEXT}\nsignal.example\nPOST\n/turn\n1000\n{}",
            hex::encode(Sha256::digest(b"body"))
        );
        let signature = hex::encode(key.sign(message.as_bytes()).to_bytes());
        let signed = Signed {
            key: &id,
            at: "1000",
            signature: &signature,
        };
        let check = |address, method, path, body: &[u8], now| {
            device(&signed, address, method, path, body, now)
        };
        assert_eq!(
            check("signal.example", "POST", "/turn", b"body", 2000),
            Ok(id.clone())
        );
        assert!(check("other.example", "POST", "/turn", b"body", 2000).is_err());
        assert!(check("signal.example", "GET", "/turn", b"body", 2000).is_err());
        assert!(check("signal.example", "POST", "/turn/revoke", b"body", 2000).is_err());
        assert!(check("signal.example", "POST", "/turn", b"other", 2000).is_err());
        assert!(check(
            "signal.example",
            "POST",
            "/turn",
            b"body",
            1001 + CLOCK_SLACK_MS
        )
        .is_err());
    }

    #[test]
    fn an_older_or_tied_grant_does_not_undo_a_removal() {
        let change = |at, allowed, turn| Change {
            id: String::new(),
            at,
            until: None,
            allowed,
            turn,
        };
        let removed = Grant::after(None, &change(5, false, false));
        assert!(!Grant::after(Some(removed), &change(4, true, true)).lets_in(9));
        assert!(!Grant::after(Some(removed), &change(5, true, true)).lets_in(9));
        let granted = Grant::after(Some(removed), &change(6, true, false));
        assert!(granted.lets_in(9) && !granted.lets_relay(9));
    }

    #[test]
    fn a_change_as_new_as_the_one_held_makes_nothing_longer() {
        let change = |until| Change {
            id: String::new(),
            at: 5,
            until,
            allowed: true,
            turn: true,
        };
        for (first, second) in [
            (Some(8), None),
            (None, Some(8)),
            (Some(8), Some(20)),
            (Some(20), Some(8)),
        ] {
            let held = Grant::after(Some(Grant::after(None, &change(first))), &change(second));
            assert_eq!(held.until, Some(8), "{first:?} then {second:?}");
        }
    }
}
