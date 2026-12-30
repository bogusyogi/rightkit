//! Who may use the relay: the owner's devices, and the changes they sign for every other device.

use std::collections::HashSet;

use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};

use crate::protocol::{unhex, verify};

const CHANGE_CONTEXT: &str = "rightkit-relay-access-v1";
const MAX_CHANGES: usize = 256;
pub const MAX_BODY_BYTES: usize = 64 * 1024;
const CLOCK_SLACK_MS: i64 = 5 * 60 * 1000;
const MAX_TIME_MS: i64 = (1 << 53) - 1;

/// One change to the access list, times in ms.
#[derive(Debug, Deserialize)]
pub struct Change {
    pub id: String,
    pub at: i64,
    #[serde(deserialize_with = "present")]
    pub until: Option<i64>,
    pub allowed: bool,
}

/// `null` is an answer; a missing `until` is not.
fn present<'de, D: Deserializer<'de>>(from: D) -> Result<Option<i64>, D::Error> {
    Option::deserialize(from)
}

/// Why a request was refused: the HTTP status and what it says.
pub type Refusal = (u16, &'static str);

/// The endpoint ids named in `text`; anything else in it is ignored.
pub fn owners(text: &str) -> HashSet<String> {
    text.split([',', ' ', '\n', '\r', '\t'])
        .filter(|id| unhex::<32>(id).is_some())
        .map(str::to_owned)
        .collect()
}

/// The device that signs and the signature, read before the body is.
pub struct Signer {
    key: [u8; 32],
    signature: [u8; 64],
}

/// `owner` says whether `key` is an owner device's.
pub fn signer(key: &str, signature: &str, owner: bool) -> Result<Signer, Refusal> {
    match (unhex(key), unhex(signature)) {
        (Some(key_bytes), Some(signature)) if owner => Ok(Signer {
            key: key_bytes,
            signature,
        }),
        _ => Err((403, "not an owner device")),
    }
}

/// The changes in `body`, once `signer` proves to have signed them for this `host`.
pub fn signed_changes(
    signer: &Signer,
    host: &str,
    body: &[u8],
    now: i64,
) -> Result<Vec<Change>, Refusal> {
    if body.len() > MAX_BODY_BYTES {
        return Err((413, "too large"));
    }
    let digest = hex::encode(Sha256::digest(body));
    let message = format!("{CHANGE_CONTEXT}\n{host}\n{digest}");
    if !verify(&signer.key, &signer.signature, message.as_bytes()) {
        return Err((403, "signature invalid"));
    }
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
