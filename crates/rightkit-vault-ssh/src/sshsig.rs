//! OpenSSH's signed-data format (PROTOCOL.sshsig): what `ssh-keygen -Y sign` and git's SSH signing produce, and
//! the only SSHSIG construction this crate makes.
//!
//! Two blobs matter. The signed data is the six raw bytes `SSHSIG`, then SSH strings: namespace, reserved (empty),
//! hash algorithm name and H(message). An agent is asked to sign exactly that signed data, so
//! [`parse_signed_data`] recognises such a request. The signature blob is the six raw bytes `SSHSIG`, a uint32
//! version (1), then SSH strings: public key blob, namespace, reserved, hash algorithm name and the signature in
//! the agent's own `string(format) string(blob)` form. The armored text wraps the base64 of that blob at 70
//! characters between BEGIN and END lines.
//!
//! The signing itself is [`sign_with`]; nothing else signs. Parsers refuse rather than repair: trailing bytes, an
//! empty or non-printable namespace, a non-empty reserved field, an unknown hash name, a digest of the wrong
//! length and a malformed armor all answer `None` or `false`.

use sha2::{Digest, Sha256, Sha512};

use crate::keys::{sign_with, verify_signature};
use crate::policy::Refusal;
use crate::wire::{base64_decode, base64_padded, Out, Reader};

const MAGIC: &[u8; 6] = b"SSHSIG";
const VERSION: u32 = 1;
const BEGIN: &str = "-----BEGIN SSH SIGNATURE-----";
const END: &str = "-----END SSH SIGNATURE-----";
const ARMOR_WIDTH: usize = 70;
/// The longest namespace accepted. The names OpenSSH uses are a few short words.
const MAX_NAMESPACE: usize = 64;

/// The hash algorithms PROTOCOL.sshsig names. Any other name is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashAlgorithm {
    Sha256,
    Sha512,
}

impl HashAlgorithm {
    /// The name the signed data and signature carry.
    pub fn name(self) -> &'static str {
        match self {
            HashAlgorithm::Sha256 => "sha256",
            HashAlgorithm::Sha512 => "sha512",
        }
    }

    /// The digest length in bytes.
    pub fn digest_len(self) -> usize {
        match self {
            HashAlgorithm::Sha256 => 32,
            HashAlgorithm::Sha512 => 64,
        }
    }

    /// H(message) under this algorithm.
    pub fn digest(self, message: &[u8]) -> Vec<u8> {
        match self {
            HashAlgorithm::Sha256 => {
                let digest = Sha256::digest(message);
                let bytes: &[u8] = AsRef::<[u8]>::as_ref(&digest);
                bytes.to_vec()
            }
            HashAlgorithm::Sha512 => {
                let digest = Sha512::digest(message);
                let bytes: &[u8] = AsRef::<[u8]>::as_ref(&digest);
                bytes.to_vec()
            }
        }
    }

    fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"sha256" => Some(HashAlgorithm::Sha256),
            b"sha512" => Some(HashAlgorithm::Sha512),
            _ => None,
        }
    }
}

/// A signed-data preamble an agent was asked to sign: its namespace and hash algorithm. The digest is not kept;
/// the agent never sees the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshSigRequest {
    /// Printable ASCII, 1 to 64 bytes, for example `git`.
    pub namespace: String,
    pub hash_algorithm: HashAlgorithm,
}

/// A namespace is 1 to 64 printable ASCII characters with no space. Anything else is refused, so the name can go
/// on a prompt as it is.
fn valid_namespace(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.len() <= MAX_NAMESPACE && bytes.iter().all(|b| b.is_ascii_graphic())
}

/// The signed data for `namespace`, `hash` and `digest`: the bytes an SSHSIG signature covers. `None` only if a
/// length does not fit a uint32.
pub(crate) fn signed_data(namespace: &[u8], hash: HashAlgorithm, digest: &[u8]) -> Option<Vec<u8>> {
    let mut out = Out::new();
    for b in MAGIC {
        out.u8(*b);
    }
    out.string(namespace);
    out.string(&[]);
    out.string(hash.name().as_bytes());
    out.string(digest);
    out.finish()
}

/// Parse signed data strictly. The data must be exactly `SSHSIG`, a valid namespace, an empty reserved string, a
/// known hash name and a digest of that hash's length, with nothing after the digest. Anything else is `None`.
pub fn parse_signed_data(data: &[u8]) -> Option<SshSigRequest> {
    let mut r = Reader::new(data.strip_prefix(MAGIC)?);
    let namespace = r.string()?;
    if !valid_namespace(namespace) {
        return None;
    }
    if !r.string()?.is_empty() {
        return None;
    }
    let hash_algorithm = HashAlgorithm::from_name(r.string()?)?;
    let digest = r.string()?;
    if digest.len() != hash_algorithm.digest_len() || !r.is_empty() {
        return None;
    }
    let namespace = std::str::from_utf8(namespace).ok()?.to_string();
    Some(SshSigRequest {
        namespace,
        hash_algorithm,
    })
}

/// Sign `message` in `namespace` with the owner's key and return the armored SSHSIG. `public_blob` must be the
/// key `secret` belongs to (see [`sign_with`], which refuses a mismatch). The namespace must be valid, or the
/// call is refused as `Malformed` before anything is signed.
pub fn sign_message(
    public_blob: &[u8],
    secret: &[u8],
    namespace: &str,
    hash: HashAlgorithm,
    message: &[u8],
) -> Result<String, Refusal> {
    if !valid_namespace(namespace.as_bytes()) {
        return Err(Refusal::Malformed);
    }
    let digest = hash.digest(message);
    let preamble = signed_data(namespace.as_bytes(), hash, &digest).ok_or(Refusal::Internal)?;
    let signature = sign_with(public_blob, secret, &preamble)?;
    let wire = signature.to_wire().ok_or(Refusal::Internal)?;
    let mut out = Out::new();
    for b in MAGIC {
        out.u8(*b);
    }
    out.u32(VERSION);
    out.string(public_blob);
    out.string(namespace.as_bytes());
    out.string(&[]);
    out.string(hash.name().as_bytes());
    out.string(&wire);
    let blob = out.finish().ok_or(Refusal::Internal)?;
    Ok(armor(&blob))
}

/// Check an armored SSHSIG over `message` in `namespace` against `public_blob`. It answers `false` on any
/// malformed armor or blob, a different key, namespace, hash or version, or a signature that does not verify.
pub fn verify_message(public_blob: &[u8], namespace: &str, message: &[u8], armored: &str) -> bool {
    let Some(blob) = dearmor(armored) else {
        return false;
    };
    let Some(body) = blob.strip_prefix(MAGIC) else {
        return false;
    };
    let mut r = Reader::new(body);
    let (Some(version), Some(key), Some(ns), Some(reserved), Some(hash_name), Some(signature)) = (
        r.u32(),
        r.string(),
        r.string(),
        r.string(),
        r.string(),
        r.string(),
    ) else {
        return false;
    };
    if version != VERSION
        || key != public_blob
        || ns != namespace.as_bytes()
        || !reserved.is_empty()
        || !r.is_empty()
    {
        return false;
    }
    let Some(hash) = HashAlgorithm::from_name(hash_name) else {
        return false;
    };
    let digest = hash.digest(message);
    let Some(preamble) = signed_data(ns, hash, &digest) else {
        return false;
    };
    verify_signature(public_blob, &preamble, signature)
}

/// The armored text of a signature blob: BEGIN line, base64 wrapped at 70 characters, END line, each ending in
/// a newline.
fn armor(blob: &[u8]) -> String {
    let encoded = base64_padded(blob);
    let mut out = String::with_capacity(encoded.len() + encoded.len() / ARMOR_WIDTH + 64);
    out.push_str(BEGIN);
    out.push('\n');
    let mut column = 0usize;
    for c in encoded.chars() {
        if column == ARMOR_WIDTH {
            out.push('\n');
            column = 0;
        }
        out.push(c);
        column += 1;
    }
    out.push('\n');
    out.push_str(END);
    out.push('\n');
    out
}

/// The blob inside an armored SSHSIG, strictly: the exact BEGIN and END lines, every body line 70 characters
/// except a last line of 1 to 70, nothing after END, and canonical base64.
fn dearmor(text: &str) -> Option<Vec<u8>> {
    let mut lines = text.lines();
    if lines.next()? != BEGIN {
        return None;
    }
    let mut body: Vec<&str> = Vec::new();
    loop {
        let line = lines.next()?;
        if line == END {
            break;
        }
        body.push(line);
    }
    if lines.next().is_some() {
        return None;
    }
    let (last, init) = body.split_last()?;
    if last.is_empty() || last.len() > ARMOR_WIDTH {
        return None;
    }
    if init.iter().any(|line| line.len() != ARMOR_WIDTH) {
        return None;
    }
    base64_decode(&body.concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::generate_ed25519;
    use std::error::Error;

    /// The raw preamble with any field the test wants to break.
    fn raw_preamble(
        namespace: &[u8],
        reserved: &[u8],
        hash: &[u8],
        digest: &[u8],
    ) -> Result<Vec<u8>, Box<dyn Error>> {
        let mut out = Out::new();
        for b in MAGIC {
            out.u8(*b);
        }
        out.string(namespace);
        out.string(reserved);
        out.string(hash);
        out.string(digest);
        Ok(out.finish().ok_or("encode")?)
    }

    #[test]
    fn signed_data_round_trips_through_the_parser() -> Result<(), Box<dyn Error>> {
        let digest = HashAlgorithm::Sha512.digest(b"message");
        let data = signed_data(b"git", HashAlgorithm::Sha512, &digest).ok_or("encode")?;
        let parsed = parse_signed_data(&data).ok_or("parse")?;
        assert_eq!(parsed.namespace, "git");
        assert_eq!(parsed.hash_algorithm, HashAlgorithm::Sha512);
        let short = HashAlgorithm::Sha256.digest(b"message");
        let data = signed_data(b"file", HashAlgorithm::Sha256, &short).ok_or("encode")?;
        let parsed = parse_signed_data(&data).ok_or("parse")?;
        assert_eq!(parsed.hash_algorithm, HashAlgorithm::Sha256);
        Ok(())
    }

    #[test]
    fn parser_refuses_every_malformed_preamble() -> Result<(), Box<dyn Error>> {
        let d512 = vec![9u8; 64];
        let d256 = vec![9u8; 32];
        // The control: a well-formed preamble parses.
        assert!(parse_signed_data(&raw_preamble(b"git", b"", b"sha512", &d512)?).is_some());
        // Trailing bytes.
        let mut trailing = raw_preamble(b"git", b"", b"sha512", &d512)?;
        trailing.push(0);
        assert!(parse_signed_data(&trailing).is_none());
        // Truncated.
        let mut cut = raw_preamble(b"git", b"", b"sha512", &d512)?;
        cut.pop();
        assert!(parse_signed_data(&cut).is_none());
        // Empty namespace.
        assert!(parse_signed_data(&raw_preamble(b"", b"", b"sha512", &d512)?).is_none());
        // Namespace with a space, a control byte, or over the limit.
        assert!(parse_signed_data(&raw_preamble(b"a b", b"", b"sha512", &d512)?).is_none());
        assert!(parse_signed_data(&raw_preamble(b"a\nb", b"", b"sha512", &d512)?).is_none());
        let long = vec![b'a'; 65];
        assert!(parse_signed_data(&raw_preamble(&long, b"", b"sha512", &d512)?).is_none());
        // Non-empty reserved field.
        assert!(parse_signed_data(&raw_preamble(b"git", b"x", b"sha512", &d512)?).is_none());
        // Unknown hash name, including a case variant.
        assert!(parse_signed_data(&raw_preamble(b"git", b"", b"md5", &d512)?).is_none());
        assert!(parse_signed_data(&raw_preamble(b"git", b"", b"SHA512", &d512)?).is_none());
        // Wrong digest length for the named hash, both ways.
        assert!(parse_signed_data(&raw_preamble(b"git", b"", b"sha512", &d256)?).is_none());
        assert!(parse_signed_data(&raw_preamble(b"git", b"", b"sha256", &d512)?).is_none());
        // Not an SSHSIG at all.
        let mut no_magic = raw_preamble(b"git", b"", b"sha512", &d512)?;
        if let Some(first) = no_magic.first_mut() {
            *first = b'X';
        }
        assert!(parse_signed_data(&no_magic).is_none());
        assert!(parse_signed_data(b"").is_none());
        assert!(parse_signed_data(b"SSHSIG").is_none());
        Ok(())
    }

    #[test]
    fn sign_and_verify_round_trip() -> Result<(), Box<dyn Error>> {
        let key = generate_ed25519()?;
        let secret = key.secret.as_slice();
        let armored = sign_message(
            &key.public_blob,
            secret,
            "git",
            HashAlgorithm::Sha512,
            b"commit body",
        )?;
        assert!(armored.starts_with(BEGIN));
        assert!(armored.trim_end().ends_with(END));
        assert!(verify_message(
            &key.public_blob,
            "git",
            b"commit body",
            &armored
        ));
        let sha = sign_message(
            &key.public_blob,
            secret,
            "file",
            HashAlgorithm::Sha256,
            b"x",
        )?;
        assert!(verify_message(&key.public_blob, "file", b"x", &sha));
        Ok(())
    }

    #[test]
    fn verification_refuses_every_mismatch() -> Result<(), Box<dyn Error>> {
        let key = generate_ed25519()?;
        let other = generate_ed25519()?;
        let armored = sign_message(
            &key.public_blob,
            key.secret.as_slice(),
            "git",
            HashAlgorithm::Sha512,
            b"commit body",
        )?;
        assert!(!verify_message(
            &key.public_blob,
            "git",
            b"changed body",
            &armored
        ));
        assert!(!verify_message(
            &key.public_blob,
            "file",
            b"commit body",
            &armored
        ));
        assert!(!verify_message(
            &other.public_blob,
            "git",
            b"commit body",
            &armored
        ));
        assert!(!verify_message(&key.public_blob, "git", b"commit body", ""));
        Ok(())
    }

    #[test]
    fn sign_refuses_a_bad_namespace_and_a_mismatched_key() -> Result<(), Box<dyn Error>> {
        let key = generate_ed25519()?;
        let other = generate_ed25519()?;
        let hash = HashAlgorithm::Sha512;
        assert_eq!(
            sign_message(&key.public_blob, key.secret.as_slice(), "", hash, b"m"),
            Err(Refusal::Malformed)
        );
        assert_eq!(
            sign_message(&key.public_blob, key.secret.as_slice(), "a b", hash, b"m"),
            Err(Refusal::Malformed)
        );
        assert_eq!(
            sign_message(&other.public_blob, key.secret.as_slice(), "git", hash, b"m"),
            Err(Refusal::KeyMaterial)
        );
        Ok(())
    }

    #[test]
    fn armor_wraps_at_seventy_and_dearmors_exactly() -> Result<(), Box<dyn Error>> {
        let blob: Vec<u8> = (0..150u8).collect();
        let text = armor(&blob);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.first().copied(), Some(BEGIN));
        assert_eq!(lines.last().copied(), Some(END));
        let body = lines.get(1..lines.len() - 1).ok_or("body")?;
        assert!(body.len() >= 2);
        assert!(body.iter().all(|l| l.len() <= ARMOR_WIDTH));
        assert_eq!(dearmor(&text), Some(blob));
        Ok(())
    }

    #[test]
    fn dearmor_refuses_malformed_armor() -> Result<(), Box<dyn Error>> {
        let good = armor(&[1u8; 100]);
        assert!(dearmor(&good).is_some());
        let no_begin = good.replacen(BEGIN, "-----BEGIN SSH SIG-----", 1);
        assert!(dearmor(&no_begin).is_none());
        let no_end = good.replacen(END, "", 1);
        assert!(dearmor(&no_end).is_none());
        let trailing = format!("{good}extra\n");
        assert!(dearmor(&trailing).is_none());
        let empty_body = format!("{BEGIN}\n{END}\n");
        assert!(dearmor(&empty_body).is_none());
        // A short line in the middle of the body.
        let short_middle = format!("{BEGIN}\n{}\n{}\n{END}\n", "A".repeat(69), "A".repeat(70));
        assert!(dearmor(&short_middle).is_none());
        // A character outside the base64 alphabet.
        let bad_char = format!("{BEGIN}\n{}\n{END}\n", "A".repeat(8) + "!");
        assert!(dearmor(&bad_char).is_none());
        Ok(())
    }
}
