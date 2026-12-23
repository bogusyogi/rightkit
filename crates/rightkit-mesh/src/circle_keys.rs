//! The circle's data key, kept in the host's durable credential store and used to seal record
//! bodies. A build whose store is not durable has no key: sealing and opening are refused.

use rightkit_credentials::{Config, Namespace, Store};
use rightkit_fs::digest::{sha256_bytes, unhex};
use rightkit_sync_keys::{DataKey, KeyManager};

use crate::MeshError;
use crate::seal::{self, PairKeys};

/// Where the key is kept: the credential namespace and the account within it.
pub struct CircleKeys {
    namespace: &'static str,
    account: &'static str,
}

fn pair_keys(key: &DataKey) -> PairKeys {
    PairKeys {
        peer: [0u8; 32],
        epoch: key.version(),
        send: *key.expose_bytes(),
        recv: *key.expose_bytes(),
    }
}

fn record_tag(collection: &str, id: &str, version: u64) -> [u8; 16] {
    let digest = sha256_bytes(format!("{collection}\u{0}{id}\u{0}{version}").as_bytes());
    let mut out = [0u8; 16];
    if let Some(full) = unhex(&digest).and_then(|bytes| <[u8; 32]>::try_from(bytes).ok()) {
        out.copy_from_slice(&full[..16]);
    }
    out
}

impl CircleKeys {
    pub const fn new(namespace: &'static str, account: &'static str) -> Self {
        CircleKeys { namespace, account }
    }

    fn manager(&self) -> Option<KeyManager> {
        let namespace = Namespace::new(self.namespace.to_string()).ok()?;
        let store = Store::open(Config::new(namespace));
        if !store.is_durable() {
            return None;
        }
        KeyManager::new(store, self.account).ok()
    }

    /// Seal `plain` under the current key, bound to `collection`, `id` and `version`.
    pub fn seal(
        &self,
        collection: &str,
        id: &str,
        version: u64,
        plain: &[u8],
    ) -> Result<Vec<u8>, MeshError> {
        let key = self
            .manager()
            .and_then(|m| m.current().ok().flatten())
            .ok_or(MeshError::Crypto("no circle key on this computer"))?;
        seal::seal(
            &pair_keys(&key),
            &[0u8; 32],
            &record_tag(collection, id, version),
            version,
            plain,
        )
    }

    /// Open a body [`CircleKeys::seal`] made, with the key of the epoch it names.
    pub fn open(
        &self,
        collection: &str,
        id: &str,
        version: u64,
        sealed: &[u8],
    ) -> Result<Vec<u8>, MeshError> {
        let epoch = sealed
            .get(1..5)
            .and_then(|raw| <[u8; 4]>::try_from(raw).ok())
            .map(u32::from_be_bytes)
            .ok_or(MeshError::Malformed("sealed record header"))?;
        let key = self
            .manager()
            .and_then(|m| m.get_version(epoch).ok().flatten())
            .ok_or(MeshError::Crypto("no circle key for that epoch"))?;
        seal::open(
            &[pair_keys(&key)],
            &[0u8; 32],
            &[0u8; 32],
            &record_tag(collection, id, version),
            sealed,
        )
        .map(|(_, plain)| plain)
    }

    /// The current key's version, 0 when there is none.
    pub fn current_epoch(&self) -> u64 {
        self.manager()
            .and_then(|m| m.current().ok().flatten())
            .map_or(0, |key| u64::from(key.version()))
    }

    /// Make a new key and return its version.
    pub fn rotate(&self) -> Option<u64> {
        self.manager()
            .and_then(|m| m.rotate().ok())
            .map(|key| u64::from(key.version()))
    }

    /// Forget every version of the key.
    pub fn erase(&self) -> bool {
        self.manager().is_some_and(|m| m.forget_all().is_ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_tag_is_the_digest_prefix_of_its_binding() {
        let digest = sha256_bytes(b"c\0i\x007");
        assert_eq!(
            record_tag("c", "i", 7).to_vec(),
            unhex(&digest).unwrap()[..16].to_vec()
        );
        assert_ne!(record_tag("c", "i", 7), record_tag("c", "i", 8));
    }
}
