//! Canonical access-recovery code generation, parsing, verifier derivation and proof signing (RP-C07).
//!
//! One shared implementation used by both native desktop (`rightpass-engine`) and WebAssembly
//! (`rightkit-vault-wasm`). The server holds only the lookup id and Ed25519 verifier, never the code.
//!
//! ```text
//! code      = "RPR1" + 26..=52 Crockford base32 symbols (130..=260 bits);
//!             case, spaces and hyphens are ignored; O -> 0, I/L -> 1.
//! lookup    = HKDF-SHA256(salt = none, ikm = canonical, info = "rightpass-recovery/1 lookup\0" || account)
//! seed      = HKDF-SHA256(salt = none, ikm = canonical, info = "rightpass-recovery/1 key\0"    || account)
//! verifier  = Ed25519 verifying key of `seed` (32 bytes)
//! signature = Ed25519(seed, "rightpass-recovery/1 proof\0" || message)
//! ```
#![forbid(unsafe_code)]

use ed25519_dalek::{Signer, SigningKey};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::codec::{hex_encode, random_array, valid_name};
use crate::error::{Error, Result};

pub const CODE_PREFIX: &str = "RPR1";
const LOOKUP_INFO: &[u8] = b"rightpass-recovery/1 lookup\0";
const KEY_INFO: &[u8] = b"rightpass-recovery/1 key\0";
const PROOF_PREFIX: &[u8] = b"rightpass-recovery/1 proof\0";
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const MIN_SYMBOLS: usize = 26;
const MAX_SYMBOLS: usize = 52;
const GENERATED_SYMBOLS: usize = 32; // 160 bits
const MAX_CODE_BYTES: usize = 128;
const MAX_MESSAGE_BYTES: usize = 4096;

fn bad_code(reason: &'static str) -> Error {
    Error::Invalid {
        what: "recovery code",
        reason,
    }
}

/// Generate a fresh 160-bit recovery code formatted in 4-character Crockford groups (`RPR1-XXXX-...`).
pub fn generate_code() -> Result<Zeroizing<String>> {
    let raw = Zeroizing::new(random_array::<20>()?);
    let mut symbols = Zeroizing::new(String::with_capacity(GENERATED_SYMBOLS));
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for byte in raw.iter() {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            let idx = ((buffer >> bits) & 0x1f) as usize;
            if let Some(&ch) = ALPHABET.get(idx) {
                symbols.push(char::from(ch));
            }
        }
    }
    let mut formatted = Zeroizing::new(String::with_capacity(4 + GENERATED_SYMBOLS + 8));
    formatted.push_str(CODE_PREFIX);
    for (i, ch) in symbols.chars().enumerate() {
        if i % 4 == 0 {
            formatted.push('-');
        }
        formatted.push(ch);
    }
    Ok(formatted)
}

/// Canonicalize a recovery code (`RPR1` + uppercase Crockford symbols, no separators).
pub fn canonicalize(code: &str) -> Result<Zeroizing<String>> {
    if code.len() > MAX_CODE_BYTES {
        return Err(bad_code("too long"));
    }
    let cleaned: Zeroizing<String> = Zeroizing::new(
        code.chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| c.to_ascii_uppercase())
            .collect(),
    );
    let body = cleaned
        .strip_prefix(CODE_PREFIX)
        .ok_or_else(|| bad_code("missing RPR1 prefix"))?;
    if !(MIN_SYMBOLS..=MAX_SYMBOLS).contains(&body.len()) {
        return Err(bad_code("symbol count out of range"));
    }
    let mut out = Zeroizing::new(String::from(CODE_PREFIX));
    for c in body.bytes() {
        let mapped = match c {
            b'O' => b'0',
            b'I' | b'L' => b'1',
            other => other,
        };
        if !ALPHABET.contains(&mapped) {
            return Err(bad_code("invalid Crockford base32 character"));
        }
        out.push(char::from(mapped));
    }
    Ok(out)
}

fn hkdf32(ikm: &[u8], prefix: &[u8], account: &str) -> Result<Zeroizing<[u8; 32]>> {
    let mut info = Vec::with_capacity(prefix.len() + account.len());
    info.extend_from_slice(prefix);
    info.extend_from_slice(account.as_bytes());
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(None, ikm)
        .expand(&info, &mut out[..])
        .map_err(|_| Error::BadKey)?;
    Ok(out)
}

/// Lookup id and Ed25519 key pair derived from one access recovery code for one account.
pub struct RecoveryKeys {
    lookup: String,
    signing: SigningKey,
}

impl RecoveryKeys {
    pub fn derive(code: &str, account: &str) -> Result<RecoveryKeys> {
        if !valid_name(account) {
            return Err(Error::Invalid {
                what: "account",
                reason: "is not a valid account id",
            });
        }
        let canonical = canonicalize(code)?;
        let lookup = hkdf32(canonical.as_bytes(), LOOKUP_INFO, account)?;
        let seed = hkdf32(canonical.as_bytes(), KEY_INFO, account)?;
        drop(canonical);
        Ok(RecoveryKeys {
            lookup: hex_encode(lookup.as_slice()),
            signing: SigningKey::from_bytes(&seed),
        })
    }

    /// 64-char hex lookup id sent to the sync server.
    pub fn lookup_id(&self) -> &str {
        &self.lookup
    }

    /// 32-byte Ed25519 public verifier key.
    pub fn verifier_bytes(&self) -> [u8; 32] {
        self.signing.verifying_key().to_bytes()
    }

    /// 64-char hex Ed25519 public verifier key.
    pub fn verifier_hex(&self) -> String {
        hex_encode(&self.verifier_bytes())
    }

    /// Sign [`recovery_proof_bytes`] of `message`.
    pub fn sign_proof(&self, message: &str) -> Result<Vec<u8>> {
        if message.len() > MAX_MESSAGE_BYTES {
            return Err(Error::Invalid {
                what: "recovery proof message",
                reason: "too long",
            });
        }
        Ok(self
            .signing
            .sign(&recovery_proof_bytes(message))
            .to_bytes()
            .to_vec())
    }
}

/// What a recovery proof signs: `"rightpass-recovery/1 proof\0"`, the suite id (u16 big-endian), the message. The
/// server verifies these same bytes.
pub fn recovery_proof_bytes(message: &str) -> Vec<u8> {
    let mut bytes = PROOF_PREFIX.to_vec();
    bytes.extend_from_slice(&crate::hybrid::SUITE_HYBRID.to_be_bytes());
    bytes.extend_from_slice(message.as_bytes());
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};

    #[test]
    fn canonicalizes_crockford_aliases_and_separators() {
        let a = canonicalize("rpr1-0o1i-l234-5678-9abc-defg-hjkm-npqr").ok();
        let b = canonicalize("RPR10011123456789ABCDEFGHJKMNPQR").ok();
        assert!(a.is_some());
        assert_eq!(
            a.as_deref().map(String::as_str),
            b.as_deref().map(String::as_str)
        );
    }

    #[test]
    fn cross_platform_vector_and_proof_signature_verify() {
        let code = "RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ";
        let k1 = RecoveryKeys::derive(code, "acct_kat_1").ok();
        let k2 = RecoveryKeys::derive("rpr1o123456789abcdefghjkmnpqrstvwxyz", "acct_kat_1").ok();
        let other_acct = RecoveryKeys::derive(code, "acct_kat_2").ok();
        assert!(k1.is_some() && k2.is_some() && other_acct.is_some());
        if let (Some(k1), Some(k2), Some(other)) = (k1, k2, other_acct) {
            assert_eq!(k1.lookup_id(), k2.lookup_id());
            assert_eq!(k1.verifier_hex(), k2.verifier_hex());
            assert_eq!(k1.lookup_id().len(), 64);
            assert_eq!(k1.verifier_hex().len(), 64);
            // Cross-account domain separation: same code must never yield the same lookup or verifier.
            assert_ne!(k1.lookup_id(), other.lookup_id());
            assert_ne!(k1.verifier_hex(), other.verifier_hex());

            let msg = "challenge-nonce-99";
            let sig_bytes = k1.sign_proof(msg).ok();
            assert!(sig_bytes.is_some());
            if let Some(sig_bytes) = sig_bytes {
                let vk = VerifyingKey::from_bytes(&k1.verifier_bytes()).ok();
                let sig = Signature::from_slice(&sig_bytes).ok();
                assert!(vk.is_some() && sig.is_some());
                if let (Some(vk), Some(sig)) = (vk, sig) {
                    let signed = recovery_proof_bytes(msg);
                    assert!(vk.verify(&signed, &sig).is_ok());
                    // Forged message must fail verification.
                    let forged = recovery_proof_bytes("challenge-nonce-100");
                    assert!(vk.verify(&forged, &sig).is_err());
                }
            }
        }
    }

    #[test]
    fn adversarial_recovery_inputs_are_refused() {
        assert!(canonicalize("RPR20123456789ABCDEFGHJKMNPQRSTV").is_err());
        assert!(canonicalize("RK1-01234-56789-ABCDE-FGHJK-MNPQR").is_err());
        assert!(canonicalize("RPR10123456789ABCDEFGHJKM").is_err()); // 25 symbols (<26)
        assert!(canonicalize(&format!("RPR1{}", "A".repeat(53))).is_err()); // >52 symbols
        assert!(canonicalize("RPR1UUUUUUUUUUUUUUUUUUUUUUUUUU").is_err()); // U not in Crockford
        assert!(canonicalize(&"A".repeat(MAX_CODE_BYTES + 1)).is_err());
        assert!(RecoveryKeys::derive("RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV", "").is_err());
        assert!(
            RecoveryKeys::derive("RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV", "bad acct").is_err()
        );
        if let Ok(keys) = RecoveryKeys::derive("RPR1-0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV", "acct_1")
        {
            let huge = "x".repeat(MAX_MESSAGE_BYTES + 1);
            assert!(keys.sign_proof(&huge).is_err());
        }
    }

    #[test]
    fn generated_code_derives_stable_verifier() {
        let code = generate_code().ok();
        assert!(code.is_some());
        if let Some(c) = code {
            let k1 = RecoveryKeys::derive(&c, "acct_123").ok();
            let k2 = RecoveryKeys::derive(&c, "acct_123").ok();
            assert!(k1.is_some() && k2.is_some());
            if let (Some(k1), Some(k2)) = (k1, k2) {
                assert_eq!(k1.lookup_id(), k2.lookup_id());
                assert_eq!(k1.verifier_hex(), k2.verifier_hex());
            }
        }
    }
}
