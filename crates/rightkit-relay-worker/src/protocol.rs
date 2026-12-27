//! The frames of the iroh relay protocol this relay reads and writes.

use ed25519_dalek::{Signature, VerifyingKey};

pub const SERVER_CHALLENGE: u8 = 0;
pub const CLIENT_AUTH: u8 = 1;
pub const SERVER_CONFIRMS_AUTH: u8 = 2;
pub const SERVER_DENIES_AUTH: u8 = 3;
pub const CLIENT_DATAGRAM: u8 = 4;
pub const CLIENT_DATAGRAM_BATCH: u8 = 5;
pub const RELAY_DATAGRAM: u8 = 6;
pub const RELAY_DATAGRAM_BATCH: u8 = 7;
pub const ENDPOINT_GONE: u8 = 8;
pub const PING: u8 = 9;
pub const PONG: u8 = 10;
pub const STATUS: u8 = 13;

pub const STATUS_HEALTHY: u8 = 0;
pub const STATUS_SAME_ENDPOINT_CONNECTED: u8 = 1;
pub const STATUS_RATE_LIMITED: u8 = 2;

pub const KEY_BYTES: usize = 32;
pub const MAX_FRAME_BYTES: usize = 64 * 1024 + 1;
const SIGNATURE_BYTES: usize = 64;
const CHALLENGE_CONTEXT: &str = "iroh-relay handshake v1 challenge signature";

pub const V2: &str = "iroh-relay-v2";
pub const V1: &str = "iroh-relay-v1";

/// The newest version both sides speak.
pub fn pick_version(offered: &str) -> Option<&'static str> {
    [V2, V1]
        .into_iter()
        .find(|ours| offered.split(',').any(|name| name.trim() == *ours))
}

pub fn frame(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + body.len());
    out.push(kind);
    out.extend_from_slice(body);
    out
}

pub fn denial(reason: &str) -> Vec<u8> {
    let text = &reason.as_bytes()[..reason.len().min(127)];
    let mut body = vec![text.len() as u8];
    body.extend_from_slice(text);
    frame(SERVER_DENIES_AUTH, &body)
}

/// The lower-case hex of exactly `N` bytes.
pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.bytes().any(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let mut out = [0; N];
    hex::decode_to_slice(text, &mut out).ok()?;
    Some(out)
}

pub fn verify(key: &[u8; KEY_BYTES], signature: &[u8; SIGNATURE_BYTES], message: &[u8]) -> bool {
    VerifyingKey::from_bytes(key).is_ok_and(|key| {
        key.verify_strict(message, &Signature::from_bytes(signature))
            .is_ok()
    })
}

/// The device a sign-in frame proves, when its signature covers `challenge`.
pub fn proven_device(bytes: &[u8], challenge: &[u8; 16]) -> Option<[u8; KEY_BYTES]> {
    let (&kind, rest) = bytes.split_first()?;
    let (key, rest) = rest.split_first_chunk::<KEY_BYTES>()?;
    let (&length, signature) = rest.split_first()?;
    let signature: &[u8; SIGNATURE_BYTES] = signature.try_into().ok()?;
    if kind != CLIENT_AUTH || usize::from(length) != SIGNATURE_BYTES {
        return None;
    }
    let message = blake3::derive_key(CHALLENGE_CONTEXT, challenge);
    verify(key, signature, &message).then_some(*key)
}

/// Turns a device's datagram frame into the one its target receives, stamped with the sender, and
/// answers the target. `None` when the frame is too short to hold its header.
pub fn restamp(bytes: &mut [u8], from: &[u8; KEY_BYTES]) -> Option<[u8; KEY_BYTES]> {
    let batch = match *bytes.first()? {
        CLIENT_DATAGRAM => false,
        CLIENT_DATAGRAM_BATCH => true,
        _ => return None,
    };
    if bytes.len() < 1 + KEY_BYTES + if batch { 3 } else { 1 } {
        return None;
    }
    let (kind, rest) = bytes.split_first_mut()?;
    let key = rest.first_chunk_mut::<KEY_BYTES>()?;
    let to = *key;
    *key = *from;
    *kind = if batch {
        RELAY_DATAGRAM_BATCH
    } else {
        RELAY_DATAGRAM
    };
    Some(to)
}
