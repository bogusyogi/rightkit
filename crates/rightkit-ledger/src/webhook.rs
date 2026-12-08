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
    for (slot, pair) in out.iter_mut().zip(bytes.as_chunks::<2>().0) {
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
