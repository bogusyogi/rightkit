//! The vault-wide integrity value (contract C5). A manifest names every item and the digest of its stored record;
//! the digest of the header and that manifest are sealed under the root key. So a record that is edited, removed,
//! added or swapped for an older one fails the check, on every unlock path, and a reader that loads only some items
//! can still check the ones it loaded. It cannot detect the whole file being replaced by an older copy of itself;
//! the sync checkpoints are what detect that.

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{StoredItem, VaultFile};
use crate::error::{Error, Result};
use crate::keys::{open, seal, Aad};
use crate::secret::{hex_encode, Key};

const DOMAIN: &str = "rightkit-password-vault/3 integrity";

/// JSON with object keys in order, so the digest does not depend on how a map was built or parsed.
fn canonical(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Object(map) => {
            out.push(b'{');
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                out.extend_from_slice(&(key.len() as u32).to_be_bytes());
                out.extend_from_slice(key.as_bytes());
                if let Some(inner) = map.get(key) {
                    canonical(inner, out);
                }
            }
            out.push(b'}');
        }
        Value::Array(items) => {
            out.push(b'[');
            for item in items {
                canonical(item, out);
                out.push(b',');
            }
            out.push(b']');
        }
        other => out.extend_from_slice(other.to_string().as_bytes()),
    }
}

fn digest_of(value: &impl Serialize) -> Result<[u8; 32]> {
    let value = serde_json::to_value(value).map_err(|_| Error::Format("vault file"))?;
    let mut bytes = Vec::new();
    canonical(&value, &mut bytes);
    Ok(Sha256::digest(&bytes).into())
}

fn item_digest(item: &StoredItem) -> Result<String> {
    Ok(hex_encode(&digest_of(item)?))
}

fn total(file: &VaultFile) -> Result<[u8; 32]> {
    #[derive(Serialize)]
    struct Covered<'a> {
        format: &'a str,
        suite: u16,
        account: &'a str,
        kdf: crate::KdfParams,
        salt: &'a str,
        root_key: &'a crate::keys::Envelope,
        collections: &'a [super::StoredCollection],
        extra: &'a std::collections::BTreeMap<String, Value>,
    }
    let header = digest_of(&Covered {
        format: &file.format,
        suite: file.suite,
        account: &file.account,
        kdf: file.kdf,
        salt: &file.salt,
        root_key: &file.root_key,
        collections: &file.collections,
        extra: &file.extra,
    })?;
    // The manifest is hashed directly: it has an entry per item and every write covers it.
    let mut hasher = Sha256::new();
    hasher.update(header);
    for (id, digest) in &file.manifest {
        hasher.update((id.len() as u32).to_be_bytes());
        hasher.update(id.as_bytes());
        hasher.update((digest.len() as u32).to_be_bytes());
        hasher.update(digest.as_bytes());
    }
    Ok(hasher.finalize().into())
}

fn aad(account: &str) -> Aad<'_> {
    Aad {
        account,
        purpose: DOMAIN,
        collection: "",
        item: "",
        revision: 0,
    }
}

/// Recompute the value after a change. `changed` is the position of the one item that changed; `None` rebuilds the
/// whole manifest.
pub(super) fn reseal(file: &mut VaultFile, root: &Key, changed: Option<usize>) -> Result<()> {
    match changed {
        Some(at) => {
            let item = file.items.get(at).ok_or(Error::Unknown("item"))?;
            let digest = item_digest(item)?;
            file.manifest.insert(item.id.clone(), digest);
        }
        None => {
            file.manifest = file
                .items
                .iter()
                .map(|item| Ok((item.id.clone(), item_digest(item)?)))
                .collect::<Result<_>>()?;
        }
    }
    let digest = total(file)?;
    file.integrity = Some(seal(root, &aad(&file.account), &digest)?);
    Ok(())
}

/// Check the file against its sealed value under `root`. `complete` says every item of the file is loaded.
pub(super) fn verify(file: &VaultFile, root: &Key, complete: bool) -> Result<()> {
    let sealed = file.integrity.as_ref().ok_or(Error::Authentication)?;
    let expected = open(root, &aad(&file.account), sealed)?;
    if expected.as_slice() != total(file)? {
        return Err(Error::Authentication);
    }
    if complete && file.manifest.len() != file.items.len() {
        return Err(Error::Authentication);
    }
    for item in &file.items {
        if file.manifest.get(&item.id) != Some(&item_digest(item)?) {
            return Err(Error::Authentication);
        }
    }
    Ok(())
}
