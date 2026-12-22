//! Secret values. Nothing here implements `Clone`, `Display` or `Serialize`, and `Debug` prints the length only.

use zeroize::{Zeroize, Zeroizing};

use crate::error::{Error, Result};

pub const KEY_LEN: usize = 32;

/// A 256-bit symmetric key, zeroed on drop.
pub struct Key(Zeroizing<[u8; KEY_LEN]>);

impl Key {
    /// A second copy, zeroed on drop like the first.
    pub(crate) fn copy(&self) -> Key {
        Key(self.0.clone())
    }

    pub(crate) fn random() -> Result<Key> {
        let mut bytes = Zeroizing::new([0u8; KEY_LEN]);
        fill_random(&mut bytes[..])?;
        Ok(Key(bytes))
    }

    pub(crate) fn from_bytes(bytes: Zeroizing<[u8; KEY_LEN]>) -> Key {
        Key(bytes)
    }

    pub(crate) fn from_slice(bytes: &[u8]) -> Result<Key> {
        if bytes.len() != KEY_LEN {
            return Err(Error::Authentication);
        }
        let mut out = Zeroizing::new([0u8; KEY_LEN]);
        out.copy_from_slice(bytes);
        Ok(Key(out))
    }

    pub(crate) fn expose(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl core::fmt::Debug for Key {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Key(32 bytes)")
    }
}

/// A secret text value (a password, a token, a seed). Zeroed on drop.
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: String) -> SecretString {
        SecretString(value)
    }

    /// The value. Call it only where the secret is about to be used or shown at the owner's request.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl core::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "SecretString({} bytes)", self.0.len())
    }
}

pub(crate) fn fill_random(out: &mut [u8]) -> Result<()> {
    getrandom::fill(out).map_err(|_| Error::Random)
}

pub(crate) fn random_id(prefix: &str) -> Result<String> {
    let mut bytes = [0u8; 16];
    fill_random(&mut bytes)?;
    let mut id = String::with_capacity(prefix.len() + 32);
    id.push_str(prefix);
    for b in bytes {
        id.push_str(&format!("{b:02x}"));
    }
    Ok(id)
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub(crate) fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// The Account Root Key of one vault (feature `root-key`). Zeroed on drop. It opens every collection key, so a host
/// holds it only to seal it under a key of its own and never stores or shows it in the clear.
#[cfg(feature = "root-key")]
pub struct RootKey(pub(crate) Key);

#[cfg(feature = "root-key")]
impl RootKey {
    /// A root key from 32 bytes the host unsealed. Whether it is this vault's root is checked by
    /// `Vault::unlock_with_root_key`, not here.
    pub fn from_bytes(bytes: &[u8; KEY_LEN]) -> RootKey {
        RootKey(Key(Zeroizing::new(*bytes)))
    }

    /// The key bytes, for the host to seal.
    pub fn expose(&self) -> &[u8; KEY_LEN] {
        self.0.expose()
    }
}

#[cfg(feature = "root-key")]
impl std::fmt::Debug for RootKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RootKey(..)")
    }
}
