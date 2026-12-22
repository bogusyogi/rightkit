//! Public key blobs, fingerprints, signature verification and the one place key bytes are handled.
//!
//! Supported: `ssh-ed25519` and `ecdsa-sha2-nistp256`. RSA is refused on purpose (see the crate docs).

use ed25519_dalek::{
    Signature as EdSignature, SigningKey as EdSigningKey, VerifyingKey as EdVerifyingKey,
};
use p256::ecdsa::{
    Signature as P256Signature, SigningKey as P256SigningKey, VerifyingKey as P256VerifyingKey,
};
use std::fmt;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::policy::Refusal;
use crate::wire::{base64_decode, base64_nopad, base64_padded, mpint_to_32, Out, Reader};

pub const ED25519: &str = "ssh-ed25519";
pub const ECDSA_P256: &str = "ecdsa-sha2-nistp256";

/// The longest owner comment `public_line` writes. Longer is refused, not cut.
const MAX_COMMENT: usize = 256;

/// A freshly generated ed25519 key: the public blob, and the raw 32-byte seed in the form [`sign_with`] reads.
pub struct GeneratedKey {
    pub public_blob: Vec<u8>,
    pub secret: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for GeneratedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratedKey")
            .field("fingerprint", &fingerprint(&self.public_blob))
            .field("secret", &"[redacted]")
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAlgorithm {
    Ed25519,
    EcdsaP256,
}

impl KeyAlgorithm {
    /// The SSH name, which is also the signature format name for these two types.
    pub fn name(self) -> &'static str {
        match self {
            KeyAlgorithm::Ed25519 => ED25519,
            KeyAlgorithm::EcdsaP256 => ECDSA_P256,
        }
    }
}

/// A parsed, validated public key. `key` is the 32-byte ed25519 point or the 65-byte uncompressed SEC1 point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    pub algorithm: KeyAlgorithm,
    pub key: Vec<u8>,
}

/// An SSH signature: the format name and the signature blob inside it. On the wire it is
/// `string(format) string(blob)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub format: String,
    pub blob: Vec<u8>,
}

impl Signature {
    /// The wire form, `string(format) string(blob)`.
    pub fn to_wire(&self) -> Option<Vec<u8>> {
        let mut out = Out::new();
        out.string(self.format.as_bytes());
        out.string(&self.blob);
        out.finish()
    }
}

/// The public key blob of an ed25519 key.
pub fn public_blob_ed25519(public: &[u8; 32]) -> Option<Vec<u8>> {
    let mut out = Out::new();
    out.string(ED25519.as_bytes());
    out.string(public);
    out.finish()
}

/// The public key blob of an ECDSA P-256 key from its 65-byte uncompressed SEC1 point.
pub fn public_blob_p256(sec1_uncompressed: &[u8]) -> Option<Vec<u8>> {
    let mut out = Out::new();
    out.string(ECDSA_P256.as_bytes());
    out.string(b"nistp256");
    out.string(sec1_uncompressed);
    out.finish()
}

/// Parse and validate a public key blob. Anything that is not a valid ed25519 or P-256 point is `None`, so an
/// RSA, nistp384, `sk-` or certificate blob is never listed and never signed for.
pub fn parse_public_blob(blob: &[u8]) -> Option<PublicKey> {
    let mut r = Reader::new(blob);
    let name = r.string()?;
    if name == ED25519.as_bytes() {
        let key = r.string()?;
        if !r.is_empty() {
            return None;
        }
        let arr: [u8; 32] = key.try_into().ok()?;
        EdVerifyingKey::from_bytes(&arr).ok()?;
        Some(PublicKey {
            algorithm: KeyAlgorithm::Ed25519,
            key: key.to_vec(),
        })
    } else if name == ECDSA_P256.as_bytes() {
        let curve = r.string()?;
        let point = r.string()?;
        if curve != b"nistp256" || !r.is_empty() || point.len() != 65 || point.first() != Some(&4) {
            return None;
        }
        P256VerifyingKey::from_sec1_bytes(point).ok()?;
        Some(PublicKey {
            algorithm: KeyAlgorithm::EcdsaP256,
            key: point.to_vec(),
        })
    } else {
        None
    }
}

/// The public key blob of an `authorized_keys` line (`<type> <base64> [comment]`). The type word must name the
/// blob's own key type and the blob must pass [`parse_public_blob`], so an RSA, nistp384, `sk-` or certificate line
/// is `None`. This is how the engine reads the `public_key` field of an SSH key item.
pub fn public_blob_from_authorized_key(line: &str) -> Option<Vec<u8>> {
    let mut words = line.split_whitespace();
    let kind = words.next()?;
    let blob = base64_decode(words.next()?)?;
    let parsed = parse_public_blob(&blob)?;
    (parsed.algorithm.name() == kind).then_some(blob)
}

/// `SHA256:` and the unpadded base64 of the SHA-256 of the blob: what `ssh-keygen -l` prints.
pub fn fingerprint(blob: &[u8]) -> String {
    let digest = Sha256::digest(blob);
    let bytes: &[u8] = AsRef::<[u8]>::as_ref(&digest);
    format!("SHA256:{}", base64_nopad(bytes))
}

/// SHA-256 of arbitrary data, for the approval prompt's request digest.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(data);
    let bytes: &[u8] = AsRef::<[u8]>::as_ref(&digest);
    let mut out = [0u8; 32];
    if bytes.len() == 32 {
        out.copy_from_slice(bytes);
    }
    out
}

/// Verify an SSH signature (`string(format) string(blob)`) over `data` with the key in `public_blob`. The format
/// name must be the key's own: a signature in another format is never accepted. `false` on any malformed input.
pub fn verify_signature(public_blob: &[u8], data: &[u8], signature: &[u8]) -> bool {
    let Some(public) = parse_public_blob(public_blob) else {
        return false;
    };
    let mut r = Reader::new(signature);
    let (Some(format), Some(blob)) = (r.string(), r.string()) else {
        return false;
    };
    if !r.is_empty() || format != public.algorithm.name().as_bytes() {
        return false;
    }
    match public.algorithm {
        KeyAlgorithm::Ed25519 => {
            let Ok(arr) = <[u8; 32]>::try_from(public.key.as_slice()) else {
                return false;
            };
            let (Ok(key), Ok(sig)) = (
                EdVerifyingKey::from_bytes(&arr),
                EdSignature::from_slice(blob),
            ) else {
                return false;
            };
            key.verify_strict(data, &sig).is_ok()
        }
        KeyAlgorithm::EcdsaP256 => {
            use p256::ecdsa::signature::Verifier as _;
            let mut inner = Reader::new(blob);
            let (Some(r_raw), Some(s_raw)) = (inner.string(), inner.string()) else {
                return false;
            };
            if !inner.is_empty() {
                return false;
            }
            let (Some(rv), Some(sv)) = (mpint_to_32(r_raw), mpint_to_32(s_raw)) else {
                return false;
            };
            let mut rs = [0u8; 64];
            let (left, right) = rs.split_at_mut(32);
            left.copy_from_slice(&rv);
            right.copy_from_slice(&sv);
            let (Ok(key), Ok(sig)) = (
                P256VerifyingKey::from_sec1_bytes(&public.key),
                P256Signature::from_slice(&rs),
            ) else {
                return false;
            };
            key.verify(data, &sig).is_ok()
        }
    }
}

/// Sign `data` with the private key `secret`. This is the only function in the crate that sees key bytes, and it
/// belongs to the engine: call it inside the engine, with `secret` read from the unlocked vault for this one call.
///
/// `secret` is the raw 32-byte ed25519 seed or P-256 scalar. The public key derived from it must equal
/// `public_blob`, so a key stored under the wrong identity is refused (`KeyMaterial`) instead of signing under
/// the wrong name. The working copy and the signing key are zeroized when they drop; the caller still owns, and
/// must zeroize, `secret` itself.
pub fn sign_with(public_blob: &[u8], secret: &[u8], data: &[u8]) -> Result<Signature, Refusal> {
    let public = parse_public_blob(public_blob).ok_or(Refusal::UnsupportedAlgorithm)?;
    match public.algorithm {
        KeyAlgorithm::Ed25519 => sign_ed25519(&public, secret, data),
        KeyAlgorithm::EcdsaP256 => sign_p256(&public, secret, data),
    }
}

fn sign_ed25519(public: &PublicKey, secret: &[u8], data: &[u8]) -> Result<Signature, Refusal> {
    use ed25519_dalek::Signer as _;
    if secret.len() != 32 {
        return Err(Refusal::KeyMaterial);
    }
    let mut seed = Zeroizing::new([0u8; 32]);
    seed.copy_from_slice(secret);
    let key = EdSigningKey::from_bytes(&seed);
    if key.verifying_key().as_bytes().as_slice() != public.key.as_slice() {
        return Err(Refusal::KeyMaterial);
    }
    let sig = key.sign(data);
    Ok(Signature {
        format: ED25519.to_string(),
        blob: sig.to_bytes().to_vec(),
    })
}

fn sign_p256(public: &PublicKey, secret: &[u8], data: &[u8]) -> Result<Signature, Refusal> {
    use p256::ecdsa::signature::Signer as _;
    let key = P256SigningKey::from_slice(secret).map_err(|_| Refusal::KeyMaterial)?;
    let point = key.verifying_key().to_sec1_point(false);
    if point.as_bytes() != public.key.as_slice() {
        return Err(Refusal::KeyMaterial);
    }
    let sig: P256Signature = key.sign(data);
    let bytes = sig.to_bytes();
    let (r, s) = bytes
        .as_slice()
        .split_at_checked(32)
        .ok_or(Refusal::Internal)?;
    let mut out = Out::new();
    out.mpint(r);
    out.mpint(s);
    Ok(Signature {
        format: ECDSA_P256.to_string(),
        blob: out.finish().ok_or(Refusal::Internal)?,
    })
}

/// Generate a new ed25519 key. The seed comes from the operating system's random source (`getrandom`); the
/// public blob is derived from it, so the two always match. The seed is zeroized when the caller drops it.
pub fn generate_ed25519() -> Result<GeneratedKey, Refusal> {
    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(seed.as_mut_slice()).map_err(|_| Refusal::Internal)?;
    let key = EdSigningKey::from_bytes(&seed);
    let public_blob =
        public_blob_ed25519(key.verifying_key().as_bytes()).ok_or(Refusal::Internal)?;
    Ok(GeneratedKey {
        public_blob,
        secret: seed,
    })
}

/// The `authorized_keys` line for `public_blob`: `<type> <base64> <comment>`, or without the comment when it is
/// empty. The blob must parse as a key this crate signs. A comment with any control character (a newline above
/// all) or over 256 bytes is refused, so one line can never become two.
pub fn public_line(public_blob: &[u8], comment: &str) -> Result<String, Refusal> {
    let parsed = parse_public_blob(public_blob).ok_or(Refusal::UnsupportedAlgorithm)?;
    if comment.len() > MAX_COMMENT || comment.chars().any(char::is_control) {
        return Err(Refusal::Malformed);
    }
    let mut line = format!("{} {}", parsed.algorithm.name(), base64_padded(public_blob));
    if !comment.is_empty() {
        line.push(' ');
        line.push_str(comment);
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    /// An `sk-` key blob (FIDO): the same layout as ed25519 under another type name. It must never parse.
    fn sk_blob() -> Result<Vec<u8>, Box<dyn Error>> {
        let mut out = Out::new();
        out.string(b"sk-ssh-ed25519@openssh.com");
        out.string(&[7u8; 32]);
        out.string(b"ssh:");
        Ok(out.finish().ok_or("encode")?)
    }

    #[test]
    fn generated_key_signs_and_verifies() -> Result<(), Box<dyn Error>> {
        let key = generate_ed25519()?;
        let sig = sign_with(&key.public_blob, key.secret.as_slice(), b"data")?;
        let wire = sig.to_wire().ok_or("wire")?;
        assert!(verify_signature(&key.public_blob, b"data", &wire));
        assert!(!verify_signature(&key.public_blob, b"other", &wire));
        Ok(())
    }

    #[test]
    fn generated_keys_differ_and_debug_hides_the_seed() -> Result<(), Box<dyn Error>> {
        let a = generate_ed25519()?;
        let b = generate_ed25519()?;
        assert_ne!(a.public_blob, b.public_blob);
        let shown = format!("{a:?}");
        assert!(!shown.contains(&format!("{:?}", a.secret.as_slice())));
        assert!(shown.contains("[redacted]"));
        Ok(())
    }

    #[test]
    fn public_line_round_trips_through_authorized_key_parsing() -> Result<(), Box<dyn Error>> {
        let key = generate_ed25519()?;
        let line = public_line(&key.public_blob, "laptop key")?;
        assert!(line.starts_with("ssh-ed25519 "));
        assert!(line.ends_with(" laptop key"));
        assert_eq!(
            public_blob_from_authorized_key(&line),
            Some(key.public_blob.clone())
        );
        let bare = public_line(&key.public_blob, "")?;
        assert_eq!(bare.split_whitespace().count(), 2);
        Ok(())
    }

    #[test]
    fn public_line_refuses_newlines_control_and_long_comments() -> Result<(), Box<dyn Error>> {
        let key = generate_ed25519()?;
        assert_eq!(
            public_line(&key.public_blob, "a\nssh-rsa AAAA"),
            Err(Refusal::Malformed)
        );
        assert_eq!(
            public_line(&key.public_blob, "a\rb"),
            Err(Refusal::Malformed)
        );
        assert_eq!(
            public_line(&key.public_blob, "a\tb"),
            Err(Refusal::Malformed)
        );
        assert_eq!(
            public_line(&key.public_blob, "a\u{0}b"),
            Err(Refusal::Malformed)
        );
        let long = "x".repeat(257);
        assert_eq!(
            public_line(&key.public_blob, &long),
            Err(Refusal::Malformed)
        );
        Ok(())
    }

    #[test]
    fn public_line_refuses_a_blob_it_cannot_sign_with() -> Result<(), Box<dyn Error>> {
        let sk = sk_blob()?;
        assert_eq!(public_line(&sk, "x"), Err(Refusal::UnsupportedAlgorithm));
        assert_eq!(parse_public_blob(&sk), None);
        Ok(())
    }

    #[test]
    fn sk_keys_are_refused_on_every_path() -> Result<(), Box<dyn Error>> {
        let sk = sk_blob()?;
        let line = format!("sk-ssh-ed25519@openssh.com {}", base64_padded(&sk));
        assert_eq!(public_blob_from_authorized_key(&line), None);
        assert_eq!(
            sign_with(&sk, &[7u8; 32], b"data"),
            Err(Refusal::UnsupportedAlgorithm)
        );
        Ok(())
    }
}
