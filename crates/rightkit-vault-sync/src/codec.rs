//! Canonical encoding, hashing, hex and serde helpers. Every signed or hashed byte string is built with [`Enc`]:
//! a domain label, then length-prefixed fields, so no two different field lists share an encoding.
//!
//! # Encoding rules (byte for byte the worker's `src/v2/codec.ts` `Enc`)
//!
//! * `str(s)` and `bytes(b)`: an 8-byte big endian length, then the bytes (UTF-8 for a string).
//! * `u64(v)`: 8 bytes, big endian. `u8(v)`: 1 byte. There is no other integer width and no padding.
//! * The domain label is the first field, written as `str`.
//! * Hashes are SHA-256 over the whole string. Hex on the wire is lower case.
//!
//! # What each string holds (the same order in `codec.ts`, `roster.ts`, `checkpoints.ts`, `log.ts`)
//!
//! | string | domain (length) | fields after the domain, in order |
//! | --- | --- | --- |
//! | operation signing bytes (`SignedOp::signing_bytes`) | `rightkit-vault-sync/op/1` (24) | `str account`, `str device`, `u64 counter`, `str collection`, `str item`, `str revision`, `u64 parent count`, `str parent`... (sorted), `u8 kind` (1 put, 2 delete), `u64 key_epoch`, `u64 roster_seq`, `bytes ciphertext_hash` (32; zeros for a delete) |
//! | envelope hash = op id (`SignedOp::envelope_hash`) | `rightkit-vault-sync/op-id/1` (27) | `bytes signing_bytes`, `bytes signature` (64) |
//! | chain link (`client::chain_link`) | `rightkit-vault-sync/chain/1` (27) | `bytes prev` (32; zeros at seq 1), `u64 seq`, `bytes envelope_hash` (32) |
//! | roster signing bytes (`RosterEntry::signing_bytes`), signed by the signer and by the new device | `rightkit-vault-sync/roster/1` (28) | `str account`, `u64 seq`, `bytes prev_hash` (32), `u8 action` (1 enroll, 2 revoke), `str device`, `bytes sign_key` (32), `bytes enc_key` (32), `str signer`, `u64 log_seq`, `bytes log_link` (32), then `u8 0` for no pairing, or `u8 1`, `bytes nonce_new` (16), `bytes nonce_approver` (16) |
//! | roster entry hash (`RosterEntry::hash`) | `rightkit-vault-sync/roster-hash/1` (33) | `bytes signing_bytes`, `bytes signature` (64), `bytes subject_signature` (64, or 0 bytes for none) |
//! | checkpoint signing bytes (`SignedCheckpoint::signing_bytes`) | `rightkit-vault-sync/checkpoint/1` (32) | `str account`, `str device`, `u64 counter`, `u64 server_seq`, `bytes chain_link` (32), `u64 roster_seq`, `bytes roster_hash` (32), `bytes heads_digest` (32) |
//! | device id (`DeviceId::derive`, first 16 bytes as hex) | `rightkit-vault-sync/device-id/1` (31) | `bytes sign_key` (32), `bytes enc_key` (32) |
//!
//! The worker rebuilds the operation, roster and checkpoint strings itself to check what a device signed and
//! recomputes the op id, the envelope hash, the roster hash and every chain link, so a byte that differs between the
//! two sides shows at the first push as `op_id_mismatch`, `chain_mismatch`, `prev_hash_mismatch` or `bad_signature`.
//! The consumer recipe builds each string by hand from this table and compares it with the crate's.

use serde::{Deserialize, Deserializer, Serializer};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

/// A SHA-256 digest.
pub type Hash = [u8; 32];

/// The hash that stands for "nothing before": the chain link at sequence 0 and a first roster entry's `prev_hash`.
pub const ZERO_HASH: Hash = [0u8; 32];

pub(crate) struct Enc(Vec<u8>);

impl Enc {
    pub(crate) fn new(domain: &str) -> Enc {
        let mut e = Enc(Vec::new());
        e.str(domain);
        e
    }

    pub(crate) fn bytes(&mut self, field: &[u8]) {
        self.0
            .extend_from_slice(&(field.len() as u64).to_be_bytes());
        self.0.extend_from_slice(field);
    }

    pub(crate) fn str(&mut self, field: &str) {
        self.bytes(field.as_bytes());
    }

    pub(crate) fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    pub(crate) fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        self.0
    }
}

pub(crate) fn sha256(data: &[u8]) -> Hash {
    Sha256::digest(data).into()
}

pub(crate) fn random_array<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| Error::Random)?;
    Ok(out)
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const T: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(T[(b >> 4) as usize] as char);
        s.push(T[(b & 15) as usize] as char);
    }
    s
}

fn nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

/// Lower-case hex only. `None` on odd length or any other character.
pub(crate) fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if !b.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(b.len() / 2);
    for pair in b.chunks(2) {
        let hi = nibble(*pair.first()?)?;
        let lo = nibble(*pair.get(1)?)?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

/// Comparison that does not stop at the first differing byte. Lengths are public.
pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Names that travel through the sync worker's record names: `[A-Za-z0-9._:@-]{1,128}`.
pub(crate) fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'@' | b'-'))
}

/// A fresh random identifier: `prefix` then 32 hex characters.
pub fn random_id(prefix: &str) -> Result<String> {
    Ok(format!("{prefix}{}", hex_encode(&random_array::<16>()?)))
}

/// serde: `Vec<u8>` as lower-case hex.
pub(crate) mod hex_vec {
    use super::*;

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> core::result::Result<S::Ok, S::Error> {
        s.serialize_str(&hex_encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> core::result::Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        hex_decode(&text).ok_or_else(|| serde::de::Error::custom("not lower-case hex"))
    }
}

/// serde: `[u8; 32]` as lower-case hex.
pub(crate) mod hex_32 {
    use super::*;

    pub fn serialize<S: Serializer>(v: &[u8; 32], s: S) -> core::result::Result<S::Ok, S::Error> {
        s.serialize_str(&hex_encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> core::result::Result<[u8; 32], D::Error> {
        let text = String::deserialize(d)?;
        let bytes =
            hex_decode(&text).ok_or_else(|| serde::de::Error::custom("not lower-case hex"))?;
        bytes
            .try_into()
            .map_err(|_| serde::de::Error::custom("expected 32 bytes"))
    }
}
