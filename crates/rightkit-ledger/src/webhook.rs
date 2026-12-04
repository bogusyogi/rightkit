//! Webhook verification. A delivery is accepted only when its signature checks against the webhook signing
//! secret, which is read from the vault at the moment of the check and dropped (C50). A verified delivery
//! carries no payload: it says that a link has news, and the host then runs an ordinary sync under the link's
//! own subject.
//!
//! The default scheme, [`HmacSha256Scheme`], is HMAC-SHA-256 over the decimal timestamp, a full stop and the
//! raw body, compared in constant time. A provider with another scheme implements [`WebhookScheme`] and gets
//! the same size, freshness and link checks.

use crate::connect::{ConnectError, Link, LinkState, Secret, SecretKind, Vault};
use crate::text::{Namespace, PersonId, SourceId};
use rightkit_crypto::{ct_eq as equal_constant_time, hmac_sha256, sha256};

/// The largest delivery body accepted, in bytes.
pub const MAX_WEBHOOK_BYTES: usize = 1_000_000;
/// How far a delivery's timestamp may be from the host's clock, in milliseconds.
pub const MAX_WEBHOOK_SKEW_MS: i64 = 300_000;

/// A delivery as the transport received it.
pub struct WebhookDelivery<'a> {
    /// The timestamp the provider signed, in Unix milliseconds.
    pub timestamp_ms: i64,
    pub body: &'a [u8],
    /// The signature as the provider sent it.
    pub signature: &'a str,
}

impl std::fmt::Debug for WebhookDelivery<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebhookDelivery(..)")
    }
}

/// A provider's signature scheme.
pub trait WebhookScheme {
    /// Whether `delivery`'s signature is valid under `secret`.
    fn verify(&self, secret: &Secret, delivery: &WebhookDelivery<'_>) -> bool;
}

/// HMAC-SHA-256 over `<timestamp>.<body>`, hex encoded, with an optional `sha256=` prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HmacSha256Scheme;

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_signature(text: &str) -> Option<[u8; 32]> {
    let text = text.strip_prefix("sha256=").unwrap_or(text);
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (slot, pair) in out.iter_mut().zip(bytes.chunks_exact(2)) {
        *slot = (hex_value(pair[0])? << 4) | hex_value(pair[1])?;
    }
    Some(out)
}

fn to_hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

fn signed_message(delivery: &WebhookDelivery<'_>) -> Vec<u8> {
    let mut message = delivery.timestamp_ms.to_string().into_bytes();
    message.push(b'.');
    message.extend_from_slice(delivery.body);
    message
}

impl WebhookScheme for HmacSha256Scheme {
    fn verify(&self, secret: &Secret, delivery: &WebhookDelivery<'_>) -> bool {
        let Some(given) = decode_signature(delivery.signature) else {
            return false;
        };
        let expected = hmac_sha256(secret.expose(), &signed_message(delivery));
        equal_constant_time(&expected, &given)
    }
}

/// A delivery that passed. It carries ids and a key, never the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedWebhook {
    pub namespace: Namespace,
    pub person: PersonId,
    pub source: SourceId,
    pub received_ms: i64,
    /// Hex SHA-256 of the signed message. The host keeps the keys it has seen for the freshness window and
    /// drops a repeat: this crate holds no state.
    pub delivery_key: String,
}

impl Link {
    /// Verify a delivery for this link. Every failure (a revoked link, an oversize body, a stale or future
    /// timestamp, a missing signing secret in the link, a bad signature) is [`ConnectError::BadSignature`]
    /// except an unreachable vault, which is [`ConnectError::VaultUnavailable`]. No context is involved: the
    /// signature is the authentication, and the host then syncs under the link's own subject.
    pub fn verify_webhook<V: Vault, W: WebhookScheme>(
        &self,
        vault: &V,
        scheme: &W,
        delivery: &WebhookDelivery<'_>,
        now_ms: i64,
    ) -> Result<VerifiedWebhook, ConnectError> {
        if self.state != LinkState::Active || delivery.body.len() > MAX_WEBHOOK_BYTES {
            return Err(ConnectError::BadSignature);
        }
        let skew = now_ms
            .checked_sub(delivery.timestamp_ms)
            .map(i64::unsigned_abs)
            .ok_or(ConnectError::BadSignature)?;
        if skew > MAX_WEBHOOK_SKEW_MS.unsigned_abs() {
            return Err(ConnectError::BadSignature);
        }
        let valid = self
            .with_secret_unchecked(vault, SecretKind::WebhookSigningSecret, |secret| {
                scheme.verify(secret, delivery)
            })
            .map_err(|error| match error {
                ConnectError::VaultUnavailable => ConnectError::VaultUnavailable,
                _ => ConnectError::BadSignature,
            })?;
        if !valid {
            return Err(ConnectError::BadSignature);
        }
        Ok(VerifiedWebhook {
            namespace: self.namespace.clone(),
            person: self.person.clone(),
            source: self.source.clone(),
            received_ms: now_ms,
            delivery_key: to_hex(&sha256(&signed_message(delivery))),
        })
    }
}
