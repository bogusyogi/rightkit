//! The pure half of verifying a signature a platform makes over a plugin request or over a user-verification result:
//! what is hashed, which kind of key the OS gave and how an RSA signature is padded. The platform's signature call
//! stays with the caller.
//!
//! What the Microsoft PasskeyManager sample does (`PluginAuthenticatorImpl.cpp`, `VerifySignatureHelper`), which this
//! follows: the data is the bytes of `pbEncodedRequest` exactly as delivered; the digest is SHA-256 of them; the key is
//! the one the OS returns for this plugin (for the user-verification result, the user-verification key), a CNG public
//! key blob; an RSA key verifies with PSS padding, SHA-256 and a 32-byte salt; any other key verifies the digest
//! directly (ECDSA).
//!
//! ASSUMPTION A5 (verify on device): the key is `BCRYPT_RSAPUBLIC_BLOB` or `BCRYPT_ECCPUBLIC_BLOB` for P-256. The
//! sample accepts any blob CNG imports; this accepts only those two and refuses every other shape (fail closed): an
//! unrecognised key is never "close enough". A P-384 key would be refused, and the refusal is the symptom to look for.

#![forbid(unsafe_code)]

use sha2::{Digest, Sha256};

/// `BCRYPT_RSAPUBLIC_MAGIC`, "RSA1", little endian.
const RSA_PUBLIC_MAGIC: u32 = 0x3141_5352;
/// `BCRYPT_ECDSA_PUBLIC_P256_MAGIC`, "ECS1", little endian.
const ECDSA_P256_PUBLIC_MAGIC: u32 = 0x3153_4345;
const MIN_RSA_BITS: u32 = 2048;
/// The PSS salt length the OS's RSA signatures use: the hash length for SHA-256 (the sample passes `cbSalt = 32`).
pub const PSS_SALT_BYTES: u32 = 32;
/// `BCRYPT_ECCKEY_BLOB` header (8) plus X and Y (32 each).
const ECDSA_P256_BLOB_LEN: usize = 8 + 32 + 32;
/// A signature longer than this is not from a key this size.
pub const MAX_SIGNATURE_BYTES: usize = 1024;

/// The two key shapes this crate verifies with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    RsaPublic,
    EcdsaP256Public,
}

fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([
        *slice.first()?,
        *slice.get(1)?,
        *slice.get(2)?,
        *slice.get(3)?,
    ]))
}

/// Recognises the key blob by its CNG magic and size. `None` means "do not verify with this": the caller refuses.
pub fn key_kind(blob: &[u8]) -> Option<KeyKind> {
    match u32_le(blob, 0)? {
        RSA_PUBLIC_MAGIC => {
            // BCRYPT_RSAKEY_BLOB: Magic, BitLength, cbPublicExp, cbModulus, cbPrime1, cbPrime2, then data.
            let bits = u32_le(blob, 4)?;
            let exp = usize::try_from(u32_le(blob, 8)?).ok()?;
            let modulus = usize::try_from(u32_le(blob, 12)?).ok()?;
            let total = 24usize.checked_add(exp)?.checked_add(modulus)?;
            // An empty exponent or modulus is no key: the header alone must not pass as one.
            (bits >= MIN_RSA_BITS && exp > 0 && modulus > 0 && blob.len() == total)
                .then_some(KeyKind::RsaPublic)
        }
        ECDSA_P256_PUBLIC_MAGIC => {
            // BCRYPT_ECCKEY_BLOB: Magic, cbKey (32 for P-256).
            (u32_le(blob, 4)? == 32 && blob.len() == ECDSA_P256_BLOB_LEN)
                .then_some(KeyKind::EcdsaP256Public)
        }
        _ => None,
    }
}

/// The digest the OS signed: SHA-256 of the bytes exactly as delivered.
pub fn request_digest(encoded_request: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(encoded_request);
    let mut out = [0u8; 32];
    for (slot, byte) in out.iter_mut().zip(digest.as_slice().iter()) {
        *slot = *byte;
    }
    out
}

/// Whether a signature is a plausible size to hand to the verifier at all: present, and no longer than
/// [`MAX_SIGNATURE_BYTES`].
pub fn signature_in_bounds(signature: &[u8]) -> bool {
    !signature.is_empty() && signature.len() <= MAX_SIGNATURE_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ecdsa_blob() -> Vec<u8> {
        let mut blob = ECDSA_P256_PUBLIC_MAGIC.to_le_bytes().to_vec();
        blob.extend_from_slice(&32u32.to_le_bytes());
        blob.extend_from_slice(&[1u8; 64]);
        blob
    }

    fn rsa_blob(bits: u32) -> Vec<u8> {
        let mut blob = RSA_PUBLIC_MAGIC.to_le_bytes().to_vec();
        blob.extend_from_slice(&bits.to_le_bytes());
        blob.extend_from_slice(&3u32.to_le_bytes());
        blob.extend_from_slice(&256u32.to_le_bytes());
        blob.extend_from_slice(&[0u8; 8]);
        blob.extend_from_slice(&[1, 0, 1]);
        blob.extend_from_slice(&[7u8; 256]);
        blob
    }

    #[test]
    fn recognises_the_two_supported_blobs() {
        assert_eq!(key_kind(&ecdsa_blob()), Some(KeyKind::EcdsaP256Public));
        assert_eq!(key_kind(&rsa_blob(2048)), Some(KeyKind::RsaPublic));
    }

    #[test]
    fn refuses_everything_else() {
        assert_eq!(key_kind(&[]), None);
        assert_eq!(key_kind(&rsa_blob(1024)), None);
        // An X.509 SubjectPublicKeyInfo is not a CNG blob.
        assert_eq!(key_kind(&[0x30, 0x59, 0x30, 0x13]), None);
        // Truncated or padded blobs.
        let mut short = ecdsa_blob();
        short.pop();
        assert_eq!(key_kind(&short), None);
        let mut long = rsa_blob(2048);
        long.push(0);
        assert_eq!(key_kind(&long), None);
    }

    #[test]
    fn refuses_an_rsa_key_with_an_empty_exponent_or_modulus() {
        for (exp, modulus) in [(0u32, 0u32), (0, 256), (3, 0)] {
            let mut blob = RSA_PUBLIC_MAGIC.to_le_bytes().to_vec();
            blob.extend_from_slice(&2048u32.to_le_bytes());
            blob.extend_from_slice(&exp.to_le_bytes());
            blob.extend_from_slice(&modulus.to_le_bytes());
            blob.extend_from_slice(&[0u8; 8]);
            blob.extend_from_slice(&vec![7u8; (exp + modulus) as usize]);
            assert_eq!(key_kind(&blob), None);
        }
    }

    #[test]
    fn an_ecdsa_key_of_another_size_is_refused() {
        let mut blob = ECDSA_P256_PUBLIC_MAGIC.to_le_bytes().to_vec();
        blob.extend_from_slice(&48u32.to_le_bytes());
        blob.extend_from_slice(&[1u8; 96]);
        assert_eq!(key_kind(&blob), None);
    }

    #[test]
    fn digest_is_sha256() {
        // SHA-256("abc") starts ba 78 16 bf and ends 15 ad.
        let d = request_digest(b"abc");
        assert_eq!(d.first(), Some(&0xba));
        assert_eq!(d.get(1..4), Some(&[0x78, 0x16, 0xbf][..]));
        assert_eq!(d.last(), Some(&0xad));
        assert_eq!(d.get(30..), Some(&[0x15, 0xad][..]));
    }

    #[test]
    fn signature_bounds_are_present_and_at_most_the_maximum() {
        assert!(!signature_in_bounds(&[]));
        assert!(signature_in_bounds(&[0x30]));
        assert!(signature_in_bounds(&vec![0u8; MAX_SIGNATURE_BYTES]));
        assert!(!signature_in_bounds(&vec![0u8; MAX_SIGNATURE_BYTES + 1]));
    }
}
