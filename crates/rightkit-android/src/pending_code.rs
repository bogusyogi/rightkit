//! The recovery code of a new vault, kept until the person says they have written it down. It is sealed under a key
//! derived from the vault's root key, so it can be read back only by whoever can unlock the vault, and it survives the
//! app being closed.

use std::path::{Path, PathBuf};

use rightkit_crypto::aead::{open, seal, Cipher, KEY_LEN};
use rightkit_crypto::hkdf_sha256;
use rightkit_vault_provider::Failure;
use zeroize::Zeroizing;

const LABEL: &[u8] = b"rightkit-android/pending-recovery-code/1";

fn path(vault_path: &Path) -> PathBuf {
    let mut name = vault_path.as_os_str().to_os_string();
    name.push(".recovery-code");
    name.into()
}

fn key(root_key: &[u8]) -> Result<Zeroizing<Vec<u8>>, Failure> {
    hkdf_sha256(root_key, &[], LABEL, KEY_LEN)
        .map(Zeroizing::new)
        .map_err(|_| Failure::internal("recovery code key"))
}

pub fn store(vault_path: &Path, root_key: &[u8], code: &str) -> Result<(), Failure> {
    let sealed = seal(
        Cipher::ChaCha20Poly1305,
        &key(root_key)?,
        LABEL,
        code.as_bytes(),
    )
    .map_err(|_| Failure::internal("sealing the recovery code"))?;
    rightkit_fs::atomic_write_private(&path(vault_path), &sealed)
        .map_err(|_| Failure::internal("a vault file could not be written"))
}

/// The code still waiting to be written down, if any. A file this key does not open reads as none.
pub fn load(vault_path: &Path, root_key: &[u8]) -> Option<Zeroizing<String>> {
    let sealed = std::fs::read(path(vault_path)).ok()?;
    let plain = open(
        Cipher::ChaCha20Poly1305,
        &key(root_key).ok()?,
        LABEL,
        &sealed,
    )
    .ok()?;
    String::from_utf8(plain).ok().map(Zeroizing::new)
}

/// The person has it: it is kept nowhere after this.
pub fn discard(vault_path: &Path) -> Result<(), Failure> {
    match std::fs::remove_file(path(vault_path)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Failure::internal("the recovery code could not be removed")),
    }
}
