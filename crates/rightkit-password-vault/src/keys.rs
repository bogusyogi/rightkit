//! Key hierarchy and sealed envelopes (file format `rightkit-password-vault/3`, suite `0x0001`).
//!
//! ```text
//! password (NFC) ──Argon2id(salt16)──HKDF-SHA-256(salt16)──┬─> vault opening key   (never leaves the device)
//!                                                          └─> Worker proof seed   (Ed25519; public half on the Worker)
//! vault opening key ──wraps──> Account Root Key (random)
//!                                   │ wraps                        │ seals
//!                              collection key (per epoch)     integrity value over the whole file
//!                                   │ wraps
//!                              item key (per revision) ──seals──> item body
//! ```
//!
//! There is no Secret Key. Every envelope is XChaCha20-Poly1305 with a fresh random nonce. Its associated data binds
//! the format, the suite, the account, the purpose and the ids it belongs to, so a record moved to another slot fails.
//! The root key's wrap also binds the key derivation settings and salt.
//!
//! An item revision is bound by [`RevAad`]: vault id, collection, item, revision id, key epoch, parents, updated
//! time, tombstone flag and purge time. A tombstone has no content, so it carries a sealed empty `mark` with the same
//! binding.
//!
//! # Device unlock record (feature `protected-unlock`, `device.rs`)
//!
//! A device that enrols keeps one record beside the vault file, named `<vault file name>.device`, never synced:
//! the Account Root Key sealed by an OS-bound key that is released only after Touch ID or Windows Hello verifies the
//! person. The master password always remains the fallback. Rotating the root key deletes the record's use: the old
//! root no longer passes the integrity check.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signer, SigningKey};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::secret::{fill_random, hex_decode, hex_encode, Key, KEY_LEN};

/// The vault file's format string, part of every envelope's associated data.
pub(crate) const FORMAT: &str = "rightkit-password-vault/3";
/// Suite `0x0001`: Argon2id, HKDF-SHA-256, XChaCha20-Poly1305, Ed25519. An unknown suite id is refused.
pub const SUITE_V1: u16 = 0x0001;
const NONCE_LEN: usize = 24;
pub(crate) const SALT_LEN: usize = 16;
const OPENING_KEY_LABEL: &[u8] = b"rightkit-password-vault/3 vault-opening-key\0";
const PROOF_SEED_LABEL: &[u8] = b"rightkit-password-vault/3 worker-auth-ed25519-seed\0";
const WORKER_AUTH_DOMAIN: &str = "WARD-WORKER-AUTH-V1";

/// Argon2id cost. The bounds reject a file that asks for too little work or for enough to exhaust the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    pub memory_kib: u32,
    pub iterations: u32,
    pub lanes: u32,
}

impl KdfParams {
    /// Memory is never below 64 MiB (contract C1).
    pub const MIN_MEMORY_KIB: u32 = 64 * 1024;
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

/// The binding of an item revision: where it belongs and the flags that say what it is.
#[derive(Clone, Copy)]
pub(crate) struct RevAad<'a> {
    pub vault: &'a str,
    pub purpose: &'a str,
    pub collection: &'a str,
    pub item: &'a str,
    pub revision: &'a str,
    pub epoch: u64,
    pub parents: &'a [String],
    pub updated_at: u64,
    pub tombstone: bool,
    pub purge_after: Option<u64>,
}

const REV_AAD_DOMAIN: &str = "rightkit-password-vault/3 revision";

/// `lp(x)`: a 4-byte big-endian length followed by the bytes of `x`.
pub(crate) fn lp(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

impl RevAad<'_> {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        lp(&mut out, REV_AAD_DOMAIN.as_bytes());
        out.extend_from_slice(&SUITE_V1.to_be_bytes());
        for field in [
            self.vault,
            self.purpose,
            self.collection,
            self.item,
            self.revision,
        ] {
            lp(&mut out, field.as_bytes());
        }
        out.extend_from_slice(&self.epoch.to_be_bytes());
        out.extend_from_slice(&(self.parents.len() as u32).to_be_bytes());
        for parent in self.parents {
            lp(&mut out, parent.as_bytes());
        }
        out.extend_from_slice(&self.updated_at.to_be_bytes());
        out.push(u8::from(self.tombstone));
        out.push(u8::from(self.purge_after.is_some()));
        out.extend_from_slice(&self.purge_after.unwrap_or(0).to_be_bytes());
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
        lp(&mut out, FORMAT.as_bytes());
        out.extend_from_slice(&SUITE_V1.to_be_bytes());
        for field in [self.account, self.purpose, self.collection, self.item] {
            lp(&mut out, field.as_bytes());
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

/// The associated data of the wrapped root key: the account, suite, key derivation settings and salt.
pub(crate) struct RootAad<'a> {
    pub account: &'a str,
    pub kdf: KdfParams,
    pub salt: &'a str,
}

impl AadEncode for RootAad<'_> {
    fn encode_aad(&self) -> Vec<u8> {
        let mut out = Aad {
            account: self.account,
            purpose: "root-key",
            collection: "",
            item: "",
            revision: 0,
        }
        .encode();
        for cost in [self.kdf.memory_kib, self.kdf.iterations, self.kdf.lanes] {
            out.extend_from_slice(&cost.to_be_bytes());
        }
        lp(&mut out, self.salt.as_bytes());
        out
    }
}

pub(crate) fn new_salt() -> Result<String> {
    let mut salt = [0u8; SALT_LEN];
    fill_random(&mut salt)?;
    Ok(hex_encode(&salt))
}

pub(crate) fn salt_bytes(salt_hex: &str) -> Result<[u8; SALT_LEN]> {
    hex_decode(salt_hex)
        .and_then(|s| <[u8; SALT_LEN]>::try_from(s).ok())
        .ok_or(Error::Format("salt"))
}

/// The two keys the master password gives (contract C1): the key that opens the vault, and the seed of the key that
/// signs the user's Worker's challenge. Both are zeroed on drop.
pub struct MasterKeys {
    opening: Key,
    proof_seed: Key,
}

impl MasterKeys {
    /// Argon2id v19 over the NFC password, then HKDF-SHA-256 into the two keys. This takes noticeable time and at
    /// least 64 MiB. It does not apply the strength floor: that is for choosing a password, not for using one.
    pub fn derive(
        password: &str,
        salt: &[u8; SALT_LEN],
        params: KdfParams,
        account: &str,
    ) -> Result<MasterKeys> {
        let stretched = stretch(password, salt, params)?;
        let hkdf = Hkdf::<Sha256>::new(Some(&salt[..]), &stretched[..]);
        let expand = |label: &[u8]| -> Result<Key> {
            let mut info = Vec::from(label);
            lp(&mut info, account.as_bytes());
            let mut out = Zeroizing::new([0u8; KEY_LEN]);
            hkdf.expand(&info, &mut out[..])
                .map_err(|_| Error::Format("key derivation failed"))?;
            Ok(Key::from_bytes(out))
        };
        Ok(MasterKeys {
            opening: expand(OPENING_KEY_LABEL)?,
            proof_seed: expand(PROOF_SEED_LABEL)?,
        })
    }

    /// `derive` with the salt as the hex text a vault header carries.
    pub fn derive_hex(
        password: &str,
        salt_hex: &str,
        params: KdfParams,
        account: &str,
    ) -> Result<MasterKeys> {
        MasterKeys::derive(password, &salt_bytes(salt_hex)?, params, account)
    }

    pub(crate) fn opening(&self) -> &Key {
        &self.opening
    }

    pub(crate) fn copy(&self) -> MasterKeys {
        MasterKeys {
            opening: self.opening.copy(),
            proof_seed: self.proof_seed.copy(),
        }
    }

    /// Both keys, to be kept only inside a sealed record. Capacity leaves room for the caller to append.
    pub(crate) fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(8 * KEY_LEN));
        out.extend_from_slice(self.opening.expose());
        out.extend_from_slice(self.proof_seed.expose());
        out
    }

    pub(crate) fn from_bytes_pair(bytes: &[u8]) -> Result<MasterKeys> {
        let ([opening, proof_seed], []) = bytes.as_chunks::<KEY_LEN>() else {
            return Err(Error::Format("password keys"));
        };
        Ok(MasterKeys {
            opening: Key::from_slice(opening)?,
            proof_seed: Key::from_slice(proof_seed)?,
        })
    }

    fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(self.proof_seed.expose())
    }

    /// The Worker proof key: the public half the user's Worker registers. It never goes anywhere else.
    pub fn proof_public_key(&self) -> [u8; 32] {
        self.signing_key().verifying_key().to_bytes()
    }

    /// Sign a Worker challenge transcript (see [`worker_auth_transcript`]).
    pub fn sign_proof(&self, transcript: &[u8]) -> [u8; 64] {
        self.signing_key().sign(transcript).to_bytes()
    }

    /// Only for the published test vectors.
    #[cfg(test)]
    pub(crate) fn expose_for_vectors(&self) -> (&[u8; KEY_LEN], &[u8; KEY_LEN]) {
        (self.opening.expose(), self.proof_seed.expose())
    }
}

impl core::fmt::Debug for MasterKeys {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("MasterKeys(2 x 32 bytes)")
    }
}

pub(crate) fn stretch(
    password: &str,
    salt: &[u8; SALT_LEN],
    params: KdfParams,
) -> Result<Zeroizing<[u8; KEY_LEN]>> {
    params.validate()?;
    let argon_params = Params::new(
        params.memory_kib,
        params.iterations,
        params.lanes,
        Some(KEY_LEN),
    )
    .map_err(|_| Error::Format("key derivation parameters out of range"))?;
    let password = crate::strength::normalize(password);
    let mut stretched = Zeroizing::new([0u8; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params)
        .hash_password_into(password.as_bytes(), salt, &mut stretched[..])
        .map_err(|_| Error::Format("key derivation failed"))?;
    Ok(stretched)
}

/// What the old proof key signs to replace the registered key (contract C2, version 1.1): the transcript with action
/// `rotate`, then the new public key, the new salt and the new cost. So the Worker stores only what was signed.
pub fn worker_rotate_transcript(
    account_id: &str,
    worker_origin: &str,
    nonce: &[u8; 16],
    expires_at_unix: u64,
    new_public_key: &[u8; 32],
    new_salt: &[u8; SALT_LEN],
    new_kdf: KdfParams,
) -> Vec<u8> {
    worker_rotate_transcript_in(
        WORKER_AUTH_DOMAIN,
        [account_id, worker_origin],
        nonce,
        expires_at_unix,
        new_public_key,
        new_salt,
        new_kdf,
    )
}

/// [`worker_rotate_transcript`] under another app's proof domain.
/// `vault` is the account id and the Worker origin.
pub fn worker_rotate_transcript_in(
    domain: &str,
    vault: [&str; 2],
    nonce: &[u8; 16],
    expires_at_unix: u64,
    new_public_key: &[u8; 32],
    new_salt: &[u8; SALT_LEN],
    new_kdf: KdfParams,
) -> Vec<u8> {
    let mut out =
        worker_auth_transcript_in(domain, vault[0], vault[1], "rotate", nonce, expires_at_unix);
    lp(&mut out, new_public_key);
    lp(&mut out, new_salt);
    for cost in [new_kdf.memory_kib, new_kdf.iterations, new_kdf.lanes] {
        out.extend_from_slice(&cost.to_be_bytes());
    }
    out
}

/// The bytes the Worker proof key signs (contract C2).
pub fn worker_auth_transcript(
    account_id: &str,
    worker_origin: &str,
    action: &str,
    nonce: &[u8; 16],
    expires_at_unix: u64,
) -> Vec<u8> {
    worker_auth_transcript_in(
        WORKER_AUTH_DOMAIN,
        account_id,
        worker_origin,
        action,
        nonce,
        expires_at_unix,
    )
}

/// [`worker_auth_transcript`] under another app's proof domain.
pub fn worker_auth_transcript_in(
    domain: &str,
    account_id: &str,
    worker_origin: &str,
    action: &str,
    nonce: &[u8; 16],
    expires_at_unix: u64,
) -> Vec<u8> {
    let mut out = Vec::new();
    for field in [
        domain.as_bytes(),
        account_id.as_bytes(),
        worker_origin.as_bytes(),
        action.as_bytes(),
        &nonce[..],
    ] {
        lp(&mut out, field);
    }
    out.extend_from_slice(&expires_at_unix.to_be_bytes());
    out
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
        let below_floor = KdfParams {
            memory_kib: 64 * 1024 - 1,
            iterations: 3,
            lanes: 1,
        };
        assert!(below_floor.validate().is_err());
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

    const VECTORS: &str = include_str!("../tests/vectors/ward-v3.json");

    /// `tests/vectors/ward-v3.json` is the file contract C1 names: the Worker and the web client test against it.
    /// It is written from this test's own values: `WARD_WRITE_VECTORS=1 cargo test ward_v3_vectors`.
    #[test]
    fn ward_v3_vectors_match_the_derivation() -> Result<()> {
        let kdf = KdfParams::recommended();
        let cases = [
            (
                "ascii",
                "correct horse battery staple",
                "acct_00000000000000000000000000000001",
            ),
            // Typed decomposed; the key is derived from the NFC form.
            (
                "needs-nfc",
                "e\u{301}te\u{301} anchor pudding violet",
                "acct_00000000000000000000000000000002",
            ),
        ];
        let salt: [u8; SALT_LEN] = core::array::from_fn(|i| i as u8);
        let nonce: [u8; 16] = core::array::from_fn(|i| 0xa0 + i as u8);
        let mut out = Vec::new();
        for (name, password, account) in cases {
            let normal = crate::strength::normalize(password);
            let stretched = stretch(password, &salt, kdf)?;
            let (prk, _) = Hkdf::<Sha256>::extract(Some(&salt[..]), &stretched[..]);
            let keys = MasterKeys::derive(password, &salt, kdf, account)?;
            let (opening, seed) = keys.expose_for_vectors();
            let origin = "https://ward-sync.example.test";
            let expires = 1_800_000_060u64;
            let transcript = worker_auth_transcript(account, origin, "prove", &nonce, expires);
            let new_salt: [u8; SALT_LEN] = core::array::from_fn(|i| 0x10 + i as u8);
            let next = MasterKeys::derive("violet anchor pudding 41", &new_salt, kdf, account)?;
            let rotate = worker_rotate_transcript(
                account,
                origin,
                &nonce,
                expires,
                &next.proof_public_key(),
                &new_salt,
                kdf,
            );
            out.push(serde_json::json!({
                "worker_rotate": {
                    "new_public_key_hex": hex_encode(&next.proof_public_key()),
                    "new_salt_hex": hex_encode(&new_salt),
                    "new_kdf": { "memory_kib": kdf.memory_kib, "iterations": kdf.iterations, "lanes": kdf.lanes },
                    "transcript_hex": hex_encode(&rotate),
                    "signature_hex": hex_encode(&keys.sign_proof(&rotate)),
                },
                "name": name,
                "password": password,
                "password_nfc_utf8_hex": hex_encode(normal.as_bytes()),
                "salt_hex": hex_encode(&salt),
                "kdf": { "memory_kib": kdf.memory_kib, "iterations": kdf.iterations, "lanes": kdf.lanes },
                "account": account,
                "argon2id_hex": hex_encode(&stretched[..]),
                "hkdf_prk_hex": hex_encode(&prk[..]),
                "vault_opening_key_hex": hex_encode(opening),
                "worker_auth_seed_hex": hex_encode(seed),
                "worker_auth_public_key_hex": hex_encode(&keys.proof_public_key()),
                "worker_auth": {
                    "account_id": account,
                    "worker_origin": origin,
                    "action": "prove",
                    "nonce_hex": hex_encode(&nonce),
                    "expires_at": expires,
                    "transcript_hex": hex_encode(&transcript),
                    "signature_hex": hex_encode(&keys.sign_proof(&transcript)),
                },
            }));
        }
        let made = serde_json::json!({
            "about": "Ward format 3 key derivation and Worker proof (contracts C1, C2). Synthetic values only.",
            "suite": SUITE_V1,
            "cases": out,
        });
        if std::env::var_os("WARD_WRITE_VECTORS").is_some() {
            let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/ward-v3.json");
            let mut text =
                serde_json::to_string_pretty(&made).map_err(|_| Error::Format("vectors"))?;
            text.push('\n');
            std::fs::write(path, text).map_err(|e| Error::Io(e.to_string()))?;
            return Ok(());
        }
        let committed: serde_json::Value =
            serde_json::from_str(VECTORS).map_err(|_| Error::Format("vectors"))?;
        assert_eq!(made, committed);
        Ok(())
    }
}
