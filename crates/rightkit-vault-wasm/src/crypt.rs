//! The byte-level constructions the enrollment surface needs and neither vault crate exposes: the canonical `Enc`
//! encoding (u64 big-endian lengths, as `rightkit-vault-sync`), HKDF and XChaCha20-Poly1305 helpers, and the sealed
//! device key set. The Account Root Key itself comes from the vault (`Vault::export_root_key`), never from a copy of
//! its derivation.
//!
//! Nothing here holds a key past its call except the `Zeroizing` values it returns.
#![deny(unsafe_code)]

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use data_encoding::HEXLOWER;
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::{CoreError, Result};
use crate::wire::EnvelopeWire;

/// A 256-bit secret, zeroed on drop.
pub(crate) type Key32 = Zeroizing<[u8; 32]>;

pub(crate) const NONCE_LEN: usize = 24;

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

pub(crate) fn random_array<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|_| CoreError::internal())?;
    Ok(out)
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

/// The device id under which a recovery code is sealed. No device can have it: an id is 32 hex digits.
const RECOVERY_CODE_SLOT: &str = "recovery-code";

/// Seal a new recovery code under the key of the device key sets, bound to the account and to a slot of its own.
pub(crate) fn seal_recovery_code(
    root: &[u8; 32],
    account: &str,
    code: &str,
) -> Result<EnvelopeWire> {
    let key = hkdf32(None, root.as_slice(), DEVICE_KEYS_KEY_INFO)?;
    seal_envelope(
        &key,
        &device_keys_aad(account, RECOVERY_CODE_SLOT),
        code.as_bytes(),
    )
}

pub(crate) fn open_recovery_code(
    root: &[u8; 32],
    account: &str,
    envelope: &EnvelopeWire,
) -> Option<Zeroizing<String>> {
    let key = hkdf32(None, root.as_slice(), DEVICE_KEYS_KEY_INFO).ok()?;
    let plain = open_envelope(
        &key,
        &device_keys_aad(account, RECOVERY_CODE_SLOT),
        envelope,
    )?;
    core::str::from_utf8(&plain)
        .ok()
        .map(|code| Zeroizing::new(code.to_string()))
}
