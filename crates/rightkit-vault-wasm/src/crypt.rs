//! The byte-level constructions the enrollment surface needs and neither vault crate exposes: the canonical `Enc`
//! encoding (u64 big-endian lengths, as `rightkit-vault-sync`), HKDF and XChaCha20-Poly1305 helpers, the Account Root
//! Key unwrap (the vault's own derivation, repeated byte for byte because the vault never hands out its root key), and
//! the sealed device key set.
//!
//! Nothing here holds a key past its call except the `Zeroizing` values it returns.
#![deny(unsafe_code)]

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use data_encoding::HEXLOWER;
use hkdf::Hkdf;
use rightkit_password_vault::{KdfParams, SecretKey};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::error::{from_vault, Code, CoreError, Result};
use crate::wire::EnvelopeWire;

/// A 256-bit secret, zeroed on drop.
pub(crate) type Key32 = Zeroizing<[u8; 32]>;

pub(crate) const NONCE_LEN: usize = 24;

/// The vault's `FORMAT` constant: part of every associated data it builds and never changed.
const VAULT_AAD_FORMAT: &str = "rightkit-password-vault/1";
const DEVICE_KEYS_DOMAIN: &str = "rightpass-web/device-keys/1";
const DEVICE_KEYS_KEY_INFO: &[u8] = b"rightpass-web/device-keys/1 key";

/// Canonical encoding: a domain label, then length-prefixed fields (8-byte big-endian length), `u64` as 8 bytes
/// big-endian. The same rules as `rightkit-vault-sync`'s `Enc`.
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

    pub(crate) fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        self.0
    }
}

pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

pub(crate) fn random_array<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| CoreError::internal())?;
    Ok(out)
}

/// A fresh random key, written straight into its `Zeroizing` home.
pub(crate) fn random_key() -> Result<Key32> {
    let mut key = Zeroizing::new([0u8; 32]);
    getrandom::fill(key.as_mut_slice()).map_err(|_| CoreError::internal())?;
    Ok(key)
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

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    HEXLOWER.encode(bytes)
}

/// Lower-case hex only.
pub(crate) fn hex_decode(text: &str) -> Option<Vec<u8>> {
    HEXLOWER.decode(text.as_bytes()).ok()
}

/// A 32-byte value from lower-case hex.
pub(crate) fn hex_32(text: &str) -> Option<[u8; 32]> {
    hex_decode(text).and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
}

/// HKDF-SHA256 to one 32-byte key.
pub(crate) fn hkdf32(salt: Option<&[u8]>, ikm: &[u8], info: &[u8]) -> Result<Key32> {
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(salt, ikm)
        .expand(info, out.as_mut_slice())
        .map_err(|_| CoreError::internal())?;
    Ok(out)
}

/// Seal with a fresh random nonce. Returns the nonce and the ciphertext with its tag.
pub(crate) fn aead_seal(
    key: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<([u8; NONCE_LEN], Vec<u8>)> {
    let cipher =
        XChaCha20Poly1305::new_from_slice(key.as_slice()).map_err(|_| CoreError::internal())?;
    let nonce = random_array::<NONCE_LEN>()?;
    let sealed = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| CoreError::internal())?;
    Ok((nonce, sealed))
}

/// Open. `None` for any failure: the caller decides which code that is.
pub(crate) fn aead_open(
    key: &[u8; 32],
    aad: &[u8],
    nonce: &[u8; NONCE_LEN],
    sealed: &[u8],
) -> Option<Zeroizing<Vec<u8>>> {
    let cipher = XChaCha20Poly1305::new_from_slice(key.as_slice()).ok()?;
    cipher
        .decrypt(&XNonce::from(*nonce), Payload { msg: sealed, aad })
        .ok()
        .map(Zeroizing::new)
}

/// Seal into the `{ n, c }` hex form every stored envelope uses.
pub(crate) fn seal_envelope(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Result<EnvelopeWire> {
    let (nonce, sealed) = aead_seal(key, aad, plaintext)?;
    Ok(EnvelopeWire {
        n: hex_encode(&nonce),
        c: hex_encode(&sealed),
    })
}

/// Open an `{ n, c }` envelope. `None` for a malformed envelope as for a wrong key or associated data.
pub(crate) fn open_envelope(
    key: &[u8; 32],
    aad: &[u8],
    envelope: &EnvelopeWire,
) -> Option<Zeroizing<Vec<u8>>> {
    let nonce = hex_decode(&envelope.n).and_then(|n| <[u8; NONCE_LEN]>::try_from(n).ok())?;
    let sealed = hex_decode(&envelope.c)?;
    aead_open(key, aad, &nonce, &sealed)
}

// ---- the vault's Account Root Key --------------------------------------------------------------------------------

/// The associated data the vault binds the wrapped root key to: format, account, purpose `root-key`, no collection or
/// item, revision 0. Each text field is a 4-byte big-endian length then the bytes; the revision is 8 bytes.
fn root_aad(account: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for field in [VAULT_AAD_FORMAT, account, "root-key", "", ""] {
        out.extend_from_slice(&(field.len() as u32).to_be_bytes());
        out.extend_from_slice(field.as_bytes());
    }
    out.extend_from_slice(&0u64.to_be_bytes());
    out
}

/// The Account Unlock Key: Argon2id over the password at the header's cost and salt, then HKDF-SHA256 keyed by the
/// Secret Key with the account bound in. Byte for byte the vault's own derivation.
fn account_unlock_key(
    password: &str,
    secret: &SecretKey,
    salt_hex: &str,
    kdf: KdfParams,
    account: &str,
) -> Result<Key32> {
    kdf.validate().map_err(from_vault)?;
    let salt = hex_decode(salt_hex)
        .filter(|s| s.len() == 16)
        .ok_or(CoreError::format("The vault header is not valid."))?;
    let params =
        Params::new(kdf.memory_kib, kdf.iterations, kdf.lanes, Some(32)).map_err(|_| {
            CoreError::new(
                Code::KdfOutOfRange,
                "key derivation parameters out of range",
            )
        })?;
    let mut stretched = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), &salt, stretched.as_mut_slice())
        .map_err(|_| CoreError::internal())?;
    let mut info = b"rightkit-password-vault/1 account-unlock-key\0".to_vec();
    info.extend_from_slice(account.as_bytes());
    hkdf32(
        Some(secret.expose_bytes().as_slice()),
        stretched.as_slice(),
        &info,
    )
}

/// What a header holds of the root key: where it is wrapped and what it is wrapped under.
pub(crate) struct SealedRoot<'a> {
    pub account: &'a str,
    pub salt_hex: &'a str,
    pub kdf: KdfParams,
    pub root_key: &'a EnvelopeWire,
}

/// Derive the Account Unlock Key from the password and the Secret Key kit and unwrap the Account Root Key. Both secrets
/// are consumed. A wrong password, a wrong Secret Key and an altered header all answer `unlock_failed`.
pub(crate) fn unlock_root(
    password: Zeroizing<String>,
    kit: Zeroizing<String>,
    sealed: &SealedRoot<'_>,
) -> Result<Key32> {
    let secret = SecretKey::parse(&kit).map_err(from_vault)?;
    drop(kit);
    let unlock = account_unlock_key(
        &password,
        &secret,
        sealed.salt_hex,
        sealed.kdf,
        sealed.account,
    )?;
    drop(secret);
    drop(password);
    unwrap_root(&unlock, sealed.account, sealed.root_key)
}

fn unwrap_root(unlock: &[u8; 32], account: &str, wrapped: &EnvelopeWire) -> Result<Key32> {
    let plain =
        open_envelope(unlock, &root_aad(account), wrapped).ok_or_else(CoreError::unlock_failed)?;
    let bytes = <[u8; 32]>::try_from(plain.as_slice()).map_err(|_| CoreError::unlock_failed())?;
    Ok(Zeroizing::new(bytes))
}

/// A header, at the lowest allowed cost, that a throwaway password and Secret Key open to a root key chosen by the
/// caller. The vault's API only unlocks from a password, so this is how a `Vault` is made to hold a root key that came
/// from elsewhere (the sealed bundle's, or the one a passkey unwrapped) without touching its internals. The vault then
/// checks that root against every collection key, exactly as it does for a real unlock.
pub(crate) struct Throwaway {
    pub kdf: KdfParams,
    pub salt_hex: String,
    pub root_key: EnvelopeWire,
    pub password: Zeroizing<String>,
    pub secret: SecretKey,
}

impl Throwaway {
    pub(crate) fn new(account: &str, root: &[u8; 32]) -> Result<Throwaway> {
        let secret = SecretKey::generate().map_err(from_vault)?;
        let password = Zeroizing::new(hex_encode(random_key()?.as_slice()));
        let kdf = KdfParams::minimum();
        let salt_hex = hex_encode(&random_array::<16>()?);
        let unlock = account_unlock_key(&password, &secret, &salt_hex, kdf, account)?;
        let root_key = seal_envelope(&unlock, &root_aad(account), root)?;
        Ok(Throwaway {
            kdf,
            salt_hex,
            root_key,
            password,
            secret,
        })
    }
}

// ---- the sealed device key set -------------------------------------------------------------------------------------

fn device_keys_aad(account: &str, device_id: &str) -> Vec<u8> {
    let mut e = Enc::new(DEVICE_KEYS_DOMAIN);
    e.str(account);
    e.str(device_id);
    e.finish()
}

/// Seal the device's two seeds (sign seed then enc seed, 64 bytes) under a key derived from the Account Root Key
/// (HKDF-SHA256, no salt, info `rightpass-web/device-keys/1 key`), bound to the account and the device id.
pub(crate) fn seal_device_keys(
    root: &[u8; 32],
    account: &str,
    device_id: &str,
    seeds: &[u8; 64],
) -> Result<EnvelopeWire> {
    let key = hkdf32(None, root.as_slice(), DEVICE_KEYS_KEY_INFO)?;
    seal_envelope(&key, &device_keys_aad(account, device_id), seeds.as_slice())
}

/// Open a sealed device key set. `None` if it does not open under this root key for this account and device.
pub(crate) fn open_device_keys(
    root: &[u8; 32],
    account: &str,
    device_id: &str,
    envelope: &EnvelopeWire,
) -> Option<Zeroizing<Vec<u8>>> {
    let key = hkdf32(None, root.as_slice(), DEVICE_KEYS_KEY_INFO).ok()?;
    let plain = open_envelope(&key, &device_keys_aad(account, device_id), envelope)?;
    (plain.len() == 64).then_some(plain)
}
