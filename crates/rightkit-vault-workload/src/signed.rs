//! The envelope every owner document travels in: a body (JSON text, carried as a string so the signed bytes are exactly the
//! bytes that are parsed), the signer's Ed25519 public key and the signature.
//!
//! ```text
//! message   = Enc("rightpass-workload/signed/1", str format, str body)
//! signature = Ed25519(owner issuer key, message)       verified strictly
//! ```
//!
//! The signer key inside the envelope is a claim. A verifier compares it with the key it pinned at enrollment and
//! refuses anything else, so an envelope can only ever be accepted for the owner the machine was enrolled by.
use ed25519_dalek::{Signature, VerifyingKey};
use rightkit_vault_sync::DeviceKeys;
use serde::{Deserialize, Serialize};

use crate::text::{ct_eq, hex_array, hex_encode, Enc};

const DOMAIN: &str = "rightpass-workload/signed/1";

/// The longest document any side reads.
pub const MAX_DOCUMENT_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signed {
    /// Which kind of document the body is (`credential::CREDENTIAL_FORMAT`, `revocation::REVOCATION_FORMAT`).
    pub format: String,
    /// The body's JSON text, exactly as signed.
    pub body: String,
    /// The signer's Ed25519 public key, 64 lower-case hex characters.
    pub issuer_sign_key: String,
    /// The signature, 128 lower-case hex characters.
    pub signature: String,
}

fn message(format: &str, body: &str) -> Vec<u8> {
    let mut e = Enc::new(DOMAIN);
    e.str(format);
    e.str(body);
    e.finish()
}

impl Signed {
    /// Signs `body` as a document of kind `format` with the owner's issuer key.
    pub fn sign(format: &str, body: String, issuer: &DeviceKeys) -> Signed {
        let signature = issuer.sign(&message(format, &body));
        Signed {
            format: format.to_string(),
            body,
            issuer_sign_key: hex_encode(&issuer.sign_public()),
            signature: hex_encode(&signature),
        }
    }

    /// The body, if this is a `format` document signed by the pinned key. Anything else is refused.
    pub fn verify(&self, format: &str, pinned: &[u8; 32]) -> Result<&str, &'static str> {
        if self.format != format {
            return Err("the document is of another kind");
        }
        let key = hex_array::<32>(&self.issuer_sign_key).ok_or("the signer key is not valid")?;
        if !ct_eq(&key, pinned) {
            return Err("the document is not signed by the owner this machine was enrolled by");
        }
        let signature = hex_array::<64>(&self.signature).ok_or("the signature is not valid")?;
        let verifying =
            VerifyingKey::from_bytes(&key).map_err(|_| "the signer key is not valid")?;
        verifying
            .verify_strict(
                &message(&self.format, &self.body),
                &Signature::from_bytes(&signature),
            )
            .map_err(|_| "the signature does not verify")?;
        Ok(&self.body)
    }

    /// One line of JSON.
    pub fn to_text(&self) -> Result<String, &'static str> {
        serde_json::to_string(self).map_err(|_| "the document could not be encoded")
    }

    /// Reads one document. Unknown fields and over-long text are refused.
    pub fn parse(text: &str) -> Result<Signed, &'static str> {
        if text.len() > MAX_DOCUMENT_BYTES {
            return Err("the document is too long");
        }
        serde_json::from_str(text.trim()).map_err(|_| "the document is not readable")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> DeviceKeys {
        DeviceKeys::generate().unwrap()
    }

    #[test]
    fn a_signed_document_verifies_for_the_pinned_key_only() {
        let owner = keys();
        let other = keys();
        let doc = Signed::sign("test/1", "{\"a\":1}".to_string(), &owner);
        assert_eq!(doc.verify("test/1", &owner.sign_public()), Ok("{\"a\":1}"));
        assert!(doc.verify("test/1", &other.sign_public()).is_err());
        assert!(doc.verify("test/2", &owner.sign_public()).is_err());
    }

    #[test]
    fn a_changed_body_or_key_is_refused() {
        let owner = keys();
        let mut doc = Signed::sign("test/1", "{\"a\":1}".to_string(), &owner);
        doc.body = "{\"a\":2}".to_string();
        assert!(doc.verify("test/1", &owner.sign_public()).is_err());
        let mut forged = Signed::sign("test/1", "{}".to_string(), &keys());
        forged.issuer_sign_key = hex_encode(&owner.sign_public());
        assert!(forged.verify("test/1", &owner.sign_public()).is_err());
    }

    #[test]
    fn text_round_trips_and_refuses_extra_fields() {
        let owner = keys();
        let doc = Signed::sign("test/1", "{}".to_string(), &owner);
        let text = doc.to_text().unwrap();
        assert_eq!(Signed::parse(&text).unwrap(), doc);
        let extra = text.replacen('{', "{\"extra\":1,", 1);
        assert!(Signed::parse(&extra).is_err());
    }
}
