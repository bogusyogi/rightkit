//! Key hierarchy and sealed envelopes.
//!
//! ```text
//! password ──Argon2id(salt)──┐
//!                            ├─HKDF-SHA256(salt = Secret Key)──> Account Unlock Key (never stored)
//! Secret Key (device, kit) ──┘                                      │ wraps
//!                                                           Account Root Key (random)
//!                                                                   │ wraps
//!                                                         collection key (random, per collection)
//!                                                                   │ wraps
//!                                                          item key (random, per item revision)
//!                                                                   │ seals
//!                                                                item body
//! ```
//!
//! Every envelope is XChaCha20-Poly1305 with a fresh random nonce. Its associated data binds the
//! format, the account, the purpose and the ids it belongs to, so a record moved to another slot fails.
//!
//! # Collection key epochs and revision binding (file format `rightkit-password-vault/2`)
//!
//! A collection has one key per epoch (1, 2, ...). Every epoch key is wrapped under the Account Root Key with
//! [`Aad`] purpose `collection-key` and the epoch in the `revision` slot, exactly as the single epoch-1 key always
//! was. Rotation adds an epoch; older epoch keys stay so older revisions open.
//!
//! An item revision made by this version is bound by [`RevAad`]: the vault id (the account id), the collection id, the
//! item id, the revision id (random 128-bit) and the key epoch. No local counter is bound, so the same sealed
//! revision opens on every device that holds the epoch key. [`RevAad::encode`] starts with its own domain string, so
//! it can never equal an [`Aad`] encoding (which starts with `FORMAT`).
//!
//! Revisions sealed by an older build bind [`Aad`] with the revision counter. They are read with that binding until
//! they are re-sealed (on export, or when the item is next saved). The `FORMAT` constant is part of every [`Aad`] and
//! must never change; the vault FILE's own `format` string is `.../2` once it carries revision graphs (`vault.rs`).
//!
//! # Device unlock record (feature `protected-unlock`, `device.rs`)
//!
//! The vault file is not changed by device unlock: its `format` stays `rightkit-password-vault/1`, so an older
//! build still opens it with the password and the Secret Key. A device that enrols keeps one separate record
//! beside the vault file, named `<vault file name>.device`, never synced with the vault and never read as part of it:
//!
//! ```text
//! { "format": "rightkit-password-vault/device/1",    // a record of another version is not used, and not deleted
//!   "account": "acct_...",                           // must equal the vault's account
//!   "mechanism": "secure-enclave" | "windows-hello", // must equal this OS's mechanism (a record copied from another OS is ignored)
//!   "blob": "<hex>" }                                // ProtectedKey::seal(Account Root Key, aad)
//!
//! Account Root Key ──sealed by──> OS-bound key (Secure Enclave P-256 / Windows Hello key credential)
//!                                 released only after Touch ID / Windows Hello verifies the person
//! ```
//!
//! The associated data of the blob is an [`Aad`] with purpose `device-root-key`, revision 1 and the account, so the
//! blob opens for that vault only. The root key is the same key the password path unwraps: a password change keeps
//! the record valid. The record is not a key and holds nothing that opens without the OS key. Deleting it, or
//! losing the OS key (biometric set changed, Windows Hello reset), only removes this shortcut: the password with
//! the Secret Key always unlocks. A future change that replaces the root key must delete every device record.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::secret::{fill_random, hex_decode, hex_encode, Key, KEY_LEN};

pub(crate) const FORMAT: &str = "rightkit-password-vault/1";
const NONCE_LEN: usize = 24;
const SALT_LEN: usize = 16;

/// Argon2id cost. The bounds reject a file that asks for too little work or for enough to exhaust the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub memory_kib: u32,
    pub iterations: u32,
    pub lanes: u32,
}

impl KdfParams {
    pub const MIN_MEMORY_KIB: u32 = 19 * 1024;
    pub const MAX_MEMORY_KIB: u32 = 1024 * 1024;
    pub const MAX_ITERATIONS: u32 = 16;
    pub const MAX_LANES: u32 = 16;

    /// 64 MiB, 3 passes, 4 lanes.
    pub const fn recommended() -> KdfParams {
        KdfParams {
            memory_kib: 64 * 1024,
            iterations: 3,
            lanes: 4,
        }
    }

    /// The lowest cost a vault file may carry. For tests and constrained hosts only.
    pub const fn minimum() -> KdfParams {
        KdfParams {
            memory_kib: Self::MIN_MEMORY_KIB,
            iterations: 2,
            lanes: 1,
        }
    }

    pub fn validate(&self) -> Result<()> {
        let ok = (Self::MIN_MEMORY_KIB..=Self::MAX_MEMORY_KIB).contains(&self.memory_kib)
            && (2..=Self::MAX_ITERATIONS).contains(&self.iterations)
            && (1..=Self::MAX_LANES).contains(&self.lanes);
        if ok {
            Ok(())
        } else {
            Err(Error::Format("key derivation parameters out of range"))
        }
    }
}

/// The 256-bit device secret that, with the password, unlocks the vault. It is made on the first
/// device, shown once for the Emergency Kit and never stored in the vault file.
pub struct SecretKey(Key);

const KIT_PREFIX: &str = "RK1";
const BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

impl SecretKey {
    pub fn generate() -> Result<SecretKey> {
        Ok(SecretKey(Key::random()?))
    }

    /// The printable form for the Emergency Kit: `RK1-` then Crockford base32 in groups of five.
    pub fn to_kit_string(&self) -> Zeroizing<String> {
        let bytes = self.0.expose();
        let mut symbols = Zeroizing::new(Vec::with_capacity(52));
        let (mut buffer, mut bits) = (0u32, 0u32);
        for &b in bytes.iter() {
            buffer = (buffer << 8) | u32::from(b);
            bits += 8;
            while bits >= 5 {
                bits -= 5;
                symbols.push(BASE32[((buffer >> bits) & 31) as usize]);
            }
        }
        if bits > 0 {
            symbols.push(BASE32[((buffer << (5 - bits)) & 31) as usize]);
        }
        let mut out = Zeroizing::new(String::from(KIT_PREFIX));
        for (i, s) in symbols.iter().enumerate() {
            if i % 5 == 0 {
                out.push('-');
            }
            out.push(*s as char);
        }
        out
    }

    /// Parse the kit form. Case, spaces and hyphens are ignored; `O` reads as `0`, `I` and `L` as `1`.
    pub fn parse(text: &str) -> Result<SecretKey> {
        let bad = Error::Invalid {
            what: "secret key",
            reason: "not a well-formed Secret Key",
        };
        let cleaned: Zeroizing<String> = Zeroizing::new(
            text.chars()
                .filter(|c| !c.is_whitespace() && *c != '-')
                .map(|c| c.to_ascii_uppercase())
                .collect(),
        );
        let body = cleaned.strip_prefix(KIT_PREFIX).ok_or(Error::Invalid {
            what: "secret key",
            reason: "not a well-formed Secret Key",
        })?;
        if body.len() != 52 {
            return Err(bad);
        }
        let mut out = Zeroizing::new([0u8; KEY_LEN]);
        let (mut buffer, mut bits, mut at) = (0u32, 0u32, 0usize);
        for c in body.bytes() {
            let c = match c {
                b'O' => b'0',
                b'I' | b'L' => b'1',
                other => other,
            };
            let Some(value) = BASE32.iter().position(|s| *s == c) else {
                return Err(bad);
            };
            buffer = (buffer << 5) | value as u32;
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                if at == KEY_LEN {
                    return Err(bad);
                }
                out[at] = ((buffer >> bits) & 0xff) as u8;
                at += 1;
            }
        }
        // 52 symbols carry 260 bits: the last four must be the zero padding `to_kit_string` wrote.
        if at != KEY_LEN || buffer & ((1 << bits) - 1) != 0 {
            return Err(bad);
        }
        Ok(SecretKey(Key::from_bytes(out)))
    }

    /// Raw bytes, for a host that keeps the Secret Key in the OS credential store.
    pub fn expose_bytes(&self) -> &[u8; KEY_LEN] {
        self.0.expose()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<SecretKey> {
        Key::from_slice(bytes)
            .map(SecretKey)
            .map_err(|_| Error::Invalid {
                what: "secret key",
                reason: "must be 32 bytes",
            })
    }
}

impl core::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("SecretKey(32 bytes)")
    }
}

/// A sealed value as it sits in the vault file: hex nonce and hex ciphertext with tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Envelope {
    pub n: String,
    pub c: String,
}

/// What an envelope is and where it belongs. All of it is authenticated.
pub(crate) struct Aad<'a> {
    pub account: &'a str,
    pub purpose: &'a str,
    pub collection: &'a str,
    pub item: &'a str,
    pub revision: u64,
}

/// The binding of an item revision (format 2): vault, collection, item, random revision id and key epoch.
pub(crate) struct RevAad<'a> {
    pub vault: &'a str,
    pub purpose: &'a str,
    pub collection: &'a str,
    pub item: &'a str,
    pub revision: &'a str,
    pub epoch: u64,
}

const REV_AAD_DOMAIN: &str = "rightkit-password-vault/2 revision";

impl RevAad<'_> {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for field in [
            REV_AAD_DOMAIN,
            self.vault,
            self.purpose,
            self.collection,
            self.item,
            self.revision,
        ] {
            out.extend_from_slice(&(field.len() as u32).to_be_bytes());
            out.extend_from_slice(field.as_bytes());
        }
        out.extend_from_slice(&self.epoch.to_be_bytes());
        out
    }
}

/// Anything that can be the associated data of an envelope.
pub(crate) trait AadEncode {
    fn encode_aad(&self) -> Vec<u8>;
}

impl AadEncode for Aad<'_> {
    fn encode_aad(&self) -> Vec<u8> {
        self.encode()
    }
}

impl AadEncode for RevAad<'_> {
    fn encode_aad(&self) -> Vec<u8> {
        self.encode()
    }
}

/// Compare two keys without stopping at the first difference.
pub(crate) fn keys_equal(a: &Key, b: &Key) -> bool {
    let mut diff = 0u8;
    for (x, y) in a.expose().iter().zip(b.expose().iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

impl Aad<'_> {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for field in [
            FORMAT,
            self.account,
            self.purpose,
            self.collection,
            self.item,
        ] {
            out.extend_from_slice(&(field.len() as u32).to_be_bytes());
            out.extend_from_slice(field.as_bytes());
        }
        out.extend_from_slice(&self.revision.to_be_bytes());
        out
    }
}

pub(crate) fn seal(key: &Key, aad: &impl AadEncode, plaintext: &[u8]) -> Result<Envelope> {
    let cipher =
        XChaCha20Poly1305::new_from_slice(key.expose()).map_err(|_| Error::Authentication)?;
    let mut nonce = [0u8; NONCE_LEN];
    fill_random(&mut nonce)?;
    let sealed = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext,
                aad: &aad.encode_aad(),
            },
        )
        .map_err(|_| Error::Authentication)?;
    Ok(Envelope {
        n: hex_encode(&nonce),
        c: hex_encode(&sealed),
    })
}

pub(crate) fn open(
    key: &Key,
    aad: &impl AadEncode,
    envelope: &Envelope,
) -> Result<Zeroizing<Vec<u8>>> {
    let nonce: [u8; NONCE_LEN] = hex_decode(&envelope.n)
        .and_then(|n| n.try_into().ok())
        .ok_or(Error::Authentication)?;
    let sealed = hex_decode(&envelope.c).ok_or(Error::Authentication)?;
    let cipher =
        XChaCha20Poly1305::new_from_slice(key.expose()).map_err(|_| Error::Authentication)?;
    cipher
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &sealed,
                aad: &aad.encode_aad(),
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| Error::Authentication)
}

pub(crate) fn wrap_key(wrapping: &Key, aad: &impl AadEncode, key: &Key) -> Result<Envelope> {
    seal(wrapping, aad, key.expose())
}

pub(crate) fn unwrap_key(wrapping: &Key, aad: &impl AadEncode, envelope: &Envelope) -> Result<Key> {
    Key::from_slice(&open(wrapping, aad, envelope)?)
}

pub(crate) fn new_salt() -> Result<String> {
    let mut salt = [0u8; SALT_LEN];
    fill_random(&mut salt)?;
    Ok(hex_encode(&salt))
}

/// Account Unlock Key: Argon2id over the password, then HKDF keyed by the Secret Key.
pub(crate) fn account_unlock_key(
    password: &str,
    secret_key: &SecretKey,
    salt_hex: &str,
    params: KdfParams,
    account: &str,
) -> Result<Key> {
    params.validate()?;
    let salt = hex_decode(salt_hex)
        .filter(|s| s.len() == SALT_LEN)
        .ok_or(Error::Format("salt"))?;
    let argon_params = Params::new(
        params.memory_kib,
        params.iterations,
        params.lanes,
        Some(KEY_LEN),
    )
    .map_err(|_| Error::Format("key derivation parameters out of range"))?;
    let mut stretched = Zeroizing::new([0u8; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params)
        .hash_password_into(password.as_bytes(), &salt, &mut stretched[..])
        .map_err(|_| Error::Format("key derivation failed"))?;
    let mut info = Vec::from(&b"rightkit-password-vault/1 account-unlock-key\0"[..]);
    info.extend_from_slice(account.as_bytes());
    let mut out = Zeroizing::new([0u8; KEY_LEN]);
    Hkdf::<Sha256>::new(Some(&secret_key.expose_bytes()[..]), &stretched[..])
        .expand(&info, &mut out[..])
        .map_err(|_| Error::Format("key derivation failed"))?;
    Ok(Key::from_bytes(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kdf_parameters_are_bounded_both_ways() {
        let weak = KdfParams {
            memory_kib: 1024,
            iterations: 3,
            lanes: 1,
        };
        let huge = KdfParams {
            memory_kib: u32::MAX,
            iterations: 3,
            lanes: 4,
        };
        assert!(weak.validate().is_err());
        assert!(huge.validate().is_err());
        assert!(KdfParams::recommended().validate().is_ok());
        assert!(KdfParams::minimum().validate().is_ok());
    }
}
