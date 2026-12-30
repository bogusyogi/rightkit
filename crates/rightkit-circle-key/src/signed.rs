//! The signed envelope and the length-prefixed encoding every signature here covers.

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

/// The public half of a device's or session's keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicKeys {
    /// Ed25519.
    pub sign: [u8; 32],
    /// X-Wing public key, the key messages are sealed to.
    pub enc: Vec<u8>,
}

/// Anything that can sign as one Ed25519 key: [`crate::Keys`], or a host's own device keys behind a small wrapper.
pub trait Sign {
    fn sign_public(&self) -> [u8; 32];
    fn sign(&self, message: &[u8]) -> [u8; 64];
}

/// `domain` then every part, each with its length, so no two inputs give the same bytes.
pub fn encode(domain: &str, parts: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in std::iter::once(&domain.as_bytes()).chain(parts) {
        out.extend_from_slice(&(part.len() as u64).to_be_bytes());
        out.extend_from_slice(part);
    }
    out
}

/// Strict Ed25519: small-order keys and malleable signatures are refused.
pub fn verify_signature(public: &[u8; 32], message: &[u8], signature: &[u8]) -> bool {
    let (Ok(key), Ok(raw)) = (
        VerifyingKey::from_bytes(public),
        <[u8; 64]>::try_from(signature),
    ) else {
        return false;
    };
    key.verify_strict(message, &Signature::from_bytes(&raw))
        .is_ok()
}

/// A document as it travels: the body is the JSON text exactly as signed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    /// Which kind of document `body` is.
    pub format: String,
    pub body: String,
    /// The signer's Ed25519 public key, hex.
    pub signer: String,
    /// Hex.
    pub signature: String,
}

/// The longest document any side reads.
const MAX_BODY_BYTES: usize = 128 * 1024;
const DOMAIN: &str = "rightkit-circle-key/signed/1";

impl Signed {
    pub fn sign(format: &str, body: String, key: &impl Sign) -> Signed {
        let signature = key.sign(&encode(DOMAIN, &[format.as_bytes(), body.as_bytes()]));
        Signed {
            format: format.to_string(),
            body,
            signer: hex::encode(key.sign_public()),
            signature: hex::encode(signature),
        }
    }

    /// The signer's key, if this is a `format` document with a good signature. Whether that key may sign is the
    /// caller's question.
    pub(crate) fn verified(&self, format: &str) -> Option<[u8; 32]> {
        if self.format != format || self.body.len() > MAX_BODY_BYTES {
            return None;
        }
        let signer = <[u8; 32]>::try_from(hex::decode(&self.signer).ok()?).ok()?;
        let signature = hex::decode(&self.signature).ok()?;
        let message = encode(DOMAIN, &[format.as_bytes(), self.body.as_bytes()]);
        verify_signature(&signer, &message, &signature).then_some(signer)
    }
}
